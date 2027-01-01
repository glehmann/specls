/**
 * @file scanner.c
 * @brief Tree-sitter external scanner for RPM specification files
 *
 * This file implements an external scanner for parsing RPM spec files with
 * Tree-sitter.
 *
 * It handles the lexical analysis of RPM spec macro syntax including:
 * - %{macro} - standard macro expansion
 * - %[expr] - macro expression evaluation
 * - %(shell) - shell command execution
 *
 * See also:
 * https://tree-sitter.github.io/tree-sitter/creating-parsers/4-external-scanners.html
 */

/* ========================================================================== */
/* INCLUDES AND MACROS                                                        */
/* ========================================================================== */

#include "tree_sitter/alloc.h"
#include "tree_sitter/array.h"
#include "tree_sitter/parser.h"

#include <string.h>

/**
 * @brief Maximum lines to scan ahead for section keywords
 *
 * This bounds the lookahead to avoid pathological cases with very large
 * conditional blocks. 2000 lines should cover most real-world specs.
 */
#define MAX_LOOKAHEAD_LINES 2000

/**
 * @brief Maximum lines to scan ahead for the closing brace of a macro
 *
 * The longest expansions are lists, like the modules of %{py3_check_import ...}
 * or the script of %{python_expand ...}, and take up to 70 lines. The limit
 * keeps a %{name being typed from taking a brace far below.
 */
#define MAX_MACRO_LINES 1000

/* The number of lines to read to find the end of a %description */
#define MAX_DESCRIPTION_LINES 200

/** Longest name of an %if macro of ALT Linux. The buffers of the names hold
 *  more characters than this, but not always the whole name. */
#define MAX_ALT_IF_LENGTH 30

/** @brief Get the number of elements in a static array */
#define ARRAY_SIZE(arr) (sizeof(arr) / sizeof((arr)[0]))

/** @brief String type alias for character arrays */
typedef Array(char) String;

/* ========================================================================== */
/* TYPES AND CONSTANTS                                                        */
/* ========================================================================== */

/**
 * @brief Token types recognized by the RPM spec scanner
 *
 * These tokens represent different types of macro syntax elements
 * that can appear in RPM specification files.
 *
 * IMPORTANT: The order must match the externals array in grammar.js
 *
 * ORDERING RATIONALE: Tokens are ordered by frequency of occurrence.
 * During error recovery, tree-sitter may try tokens in order, so placing
 * the most common tokens first improves recovery behavior:
 *
 * 1. SIMPLE_MACRO (%name) - by far the most common pattern (~80% of macros)
 * 2. Other macro types - less common but still frequent
 * 3. Conditional tokens - used in control flow
 * 4. Context-specific tokens (EXPAND_CODE, SCRIPT_CODE) - rare, only valid
 *    in specific contexts like %{expand:...} or %(...)
 */
enum TokenType {
    /* Most common tokens first for better error recovery */
    SIMPLE_MACRO,          /**< Simple macro expansion: %name */
    PARAMETRIC_MACRO_NAME, /**< Macro name at line start for parametric
                              expansion */
    NEGATED_MACRO,         /**< Negated macro expansion: %!name */
    SPECIAL_MACRO,   /**< Special macro variables: %*, %**, %#, %0-9, %nil */
    ESCAPED_PERCENT, /**< Escaped percent sign: %% */
    /* Context-aware conditional tokens for distinguishing top-level vs
       scriptlet */
    TOP_LEVEL_IF,      /**< %if at top-level or containing section keywords */
    TOP_LEVEL_IFARCH,  /**< %ifarch at top-level */
    TOP_LEVEL_IFNARCH, /**< %ifnarch at top-level */
    TOP_LEVEL_IFOS,    /**< %ifos at top-level */
    TOP_LEVEL_IFNOS,   /**< %ifnos at top-level */
    /* Subsection context tokens (description, package, sourcelist, patchlist)
     */
    SUBSECTION_IF,      /**< %if inside subsection (text content) */
    SUBSECTION_IFARCH,  /**< %ifarch inside subsection */
    SUBSECTION_IFNARCH, /**< %ifnarch inside subsection */
    SUBSECTION_IFOS,    /**< %ifos inside subsection */
    SUBSECTION_IFNOS,   /**< %ifnos inside subsection */
    /* Scriptlet section context tokens */
    SCRIPTLET_IF, /**< %if inside scriptlet section without section keywords */
    SCRIPTLET_IFARCH,  /**< %ifarch inside scriptlet section */
    SCRIPTLET_IFNARCH, /**< %ifnarch inside scriptlet section */
    SCRIPTLET_IFOS,    /**< %ifos inside scriptlet section */
    SCRIPTLET_IFNOS,   /**< %ifnos inside scriptlet section */
    /* Files section context tokens */
    FILES_IF,      /**< %if inside %files section */
    FILES_IFARCH,  /**< %ifarch inside %files section */
    FILES_IFNARCH, /**< %ifnarch inside %files section */
    FILES_IFOS,    /**< %ifos inside %files section */
    FILES_IFNOS,   /**< %ifnos inside %files section */
    /* Context-specific tokens - only valid in specific macro contexts */
    EXPAND_CODE,  /**< Raw text inside %{expand:...} with balanced braces */
    SCRIPT_CODE,  /**< Raw text inside %(...) with balanced parentheses */
    HASH_WORD,    /**< A word starting with # in a free text tag */
    URL_FRAGMENT, /**< A # and the text after it, in a URL or a path */
    /* Scriptlet section tokens with word boundary checking */
    SECTION_PREP,                   /**< %prep with word boundary */
    SECTION_GENERATE_BUILDREQUIRES, /**< %generate_buildrequires with word
                                       boundary */
    SECTION_CONF,                   /**< %conf with word boundary */
    SECTION_BUILD,                  /**< %build with word boundary */
    SECTION_INSTALL,                /**< %install with word boundary */
    SECTION_CHECK,                  /**< %check with word boundary */
    SECTION_CLEAN,                  /**< %clean with word boundary */
    /* Zero-width marker before a macro joined to the previous part of a
       dependency name, without blanks between them */
    MACRO_JOIN,
    SAME_LINE, /**< Zero-width, before a macro on the same line */
    /* Zero-width marker before a macro definition line in text content */
    TEXT_MACRO_DEFINITION_START, /**< Before %define/%global/%undefine at line
                                    start inside text */
    /* Newline token for explicit line termination */
    NEWLINE,        /**< Newline character for line-sensitive contexts */
    END_OF_FILE,    /**< Empty token at the end of the file */
    MACRO_CLOSE,    /**< Closing brace of a macro expansion */
    MACRO_LINE_END, /**< Line end inside a macro expansion */
    VALUE,          /**< Never emitted: the value of a tag, or a tag */
    EMPTY_LINE_END, /**< Line end after a missing value or tag */
    VERSION_VALUE,  /**< Never emitted: the version after an operator */
    EXTRA_TEXT,     /**< Text after %else or %endif */
    NO_CONDITION,   /**< Zero-width, after %ifpython2 */
    LONE_PERCENT,   /**< A % that starts no macro, like before a blank */
    ERROR_SENTINEL, /**< Valid only during error recovery */
    PERCENT,        /**< The % of a macro named like a section, %post_service */
    FILES_ENDING_IF, /**< %if in the body, whose last section is a %files */
    FILES_ENDING_IFARCH,
    FILES_ENDING_IFNARCH,
    FILES_ENDING_IFOS,
    FILES_ENDING_IFNOS,
    DESCRIPTION_ENDING_IF, /**< %if before the body, with text after it */
    DESCRIPTION_ENDING_IFARCH,
    DESCRIPTION_ENDING_IFNARCH,
    DESCRIPTION_ENDING_IFOS,
    DESCRIPTION_ENDING_IFNOS,
    KEYWORD_MACRO,  /**< Name of a macro that is also a keyword, %pre */
    CHANGELOG_LINE, /**< Never emitted, valid only in a changelog entry */
    LONE_QUOTE,     /**< A quote that no other one closes on its line */
    SECTION_TEXT    /**< %files inside a line of a script */
};

/**
 * @brief Main scanner state structure
 *
 * Contains cached lookahead results to avoid expensive repeated scans.
 * When parsing nested conditionals, we often need to scan ahead to check
 * if the block contains section keywords. Caching avoids re-scanning
 * the same content for each nested conditional.
 */
struct Scanner {
    bool lookahead_cache_valid; /**< Whether cached result is valid */
    bool lookahead_has_section; /**< Cached result: found section keyword? */
    bool last_line_ended;       /**< Whether the end of file ended a line */
    bool no_condition;          /**< The last conditional takes none */
    bool shell_unclosed;        /**< An unfinished %(...) ends at a section */
};

/**
 * @brief RPM spec keywords that should not be matched as simple macros
 *
 * These are reserved words that have special meaning in RPM specs.
 * The scanner must NOT match these as SIMPLE_MACRO tokens.
 *
 * Note: Section keywords (prep, build, install, etc.) are in SECTION_KEYWORDS.
 * The is_keyword() function checks both arrays.
 */
static const char *const KEYWORDS[] = {
    /* Conditionals */
    "if",
    "elif",
    "else",
    "endif",
    "ifarch",
    "ifnarch",
    "elifarch",
    "ifos",
    "ifnos",
    "elifos",
    /* Definitions */
    "define",
    "global",
    "undefine",
    /* Special macros handled by grammar */
    "setup",
    "autosetup",
    "patch",
    "autopatch",
    /* The other builtins are left out on purpose: %dump on its own, and
     * %error with its message, are like any other macro */
    "dnl",
    /* End marker */
    NULL,
};

/**
 * @brief Subsection keywords for metadata sections
 *
 * These define package metadata and don't contain shell code.
 */
static const char *const SUBSECTION_KEYWORDS[] = {
    "package",
    "description",
    "sourcelist",
    "patchlist",
    "changelog",
    /* End marker */
    NULL,
};

/**
 * @brief Section keywords that indicate top-level context
 *
 * When a %if body contains any of these keywords, it should be
 * parsed as a top-level conditional, not a scriptlet-level one.
 */
static const char *const SCRIPTLET_KEYWORDS[] = {
    /* Main sections */
    "prep",
    "generate_buildrequires",
    "conf",
    "build",
    "install",
    "check",
    "clean",
    /* Runtime scriptlets */
    "pre",
    "post",
    "preun",
    "postun",
    "pretrans",
    "posttrans",
    "preuntrans",
    "postuntrans",
    "verifyscript",
    /* Triggers */
    "trigger", /* The same as triggerin */
    "triggerin",
    "triggerun",
    "triggerpostun",
    "triggerprein",
    /* File triggers */
    "filetriggerin",
    "filetriggerun",
    "filetriggerpostun",
    "transfiletriggerin",
    "transfiletriggerun",
    "transfiletriggerpostun",
    /* End marker */
    NULL,
};

/**
 * @brief File directive keywords that should only be blocked in %files context
 *
 * These keywords have special meaning in %files sections but can be valid
 * macro names in shell scriptlets. Only block them as SIMPLE_MACRO when
 * we're in a %files context.
 */
static const char *const FILES_KEYWORDS[] = {
    "defattr",
    "attr",
    "config",
    "doc",
    "docdir",
    "dir",
    "license",
    "verify",
    "ghost",
    "exclude",
    "artifact",
    "missingok",
    "readme",
    /* End marker */
    NULL,
};

/* ========================================================================== */
/* HELPER FUNCTIONS                                                           */
/* ========================================================================== */

/**
 * @brief Check if character is an ASCII blank, line ends included
 *
 * isspace() only accepts the values of an unsigned char: it reads outside its
 * table for the other characters.
 */
static inline bool is_space(int32_t c)
{
    return c == ' ' || (c >= '\t' && c <= '\r');
}

/**
 * @brief Check if character is an ASCII digit, see is_space()
 */
static inline bool is_digit(int32_t c)
{
    return c >= '0' && c <= '9';
}

/**
 * @brief Check if character is valid identifier start (letter or underscore)
 */
static inline bool is_identifier_start(int32_t c)
{
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '_';
}

/**
 * @brief Check if a character can start a valid macro after %
 *
 * Returns true if the character following % could be the start of:
 * - %% (escaped percent)
 * - %{...} (braced macro)
 * - %(...) (shell macro)
 * - %[...] (expression macro)
 * - %!name or %!?name (negated/conditional)
 * - %?name (conditional)
 * - %name (simple macro - starts with letter or underscore)
 * - %* or %** (special macro)
 * - %# (special macro)
 * - %0-%9 (positional argument)
 *
 * @param c The character following %
 * @return true if this could start a valid macro, false otherwise
 */
static inline bool is_macro_start(int32_t c)
{
    return c == '%' || c == '{' || c == '(' || c == '[' || c == '!' ||
           c == '?' || c == '*' || c == '#' || is_identifier_start(c) ||
           is_digit(c);
}

/**
 * @brief Check if character is valid identifier continuation
 */
static inline bool is_identifier_char(int32_t c)
{
    return is_identifier_start(c) || is_digit(c);
}

/**
 * @brief Check if character is horizontal whitespace (space or tab)
 *
 * Unlike is_space(), this excludes newlines and other vertical whitespace.
 * Used for same-line whitespace checks.
 */
static inline bool is_horizontal_space(int32_t c)
{
    return c == ' ' || c == '\t';
}

/**
 * @brief Check if identifier matches a literal string
 *
 * Compares a length-prefixed string against a null-terminated literal.
 * More readable than the raw (len == X && strncmp(...) == 0) pattern.
 *
 * @param literal The null-terminated string to compare against
 * @param id The identifier buffer (not null-terminated)
 * @param len Length of the identifier
 * @return true if they match, false otherwise
 */
static inline bool strequal(const char *literal, const char *id, size_t len)
{
    size_t lit_len = strlen(literal);
    return len == lit_len && strncmp(id, literal, lit_len) == 0;
}

/**
 * @brief Check if an identifier starts with the name of a section
 *
 * rpm ignores the case of these names: %Description is a section.
 */
static bool starts_with_section(const char *section, const char *id, size_t len)
{
    for (size_t i = 0; section[i] != '\0'; i++) {
        if (i >= len ||
            (id[i] != section[i] &&
             (id[i] < 'A' || id[i] > 'Z' || id[i] - 'A' + 'a' != section[i]))) {
            return false;
        }
    }
    return true;
}

static inline bool is_files(const char *id, size_t len)
{
    return len == 5 && starts_with_section("files", id, len);
}

/**
 * @brief Check if an identifier is one of the names of sections of an array
 */
static bool
matches_section_array(const char *id, size_t len, const char *const *sections)
{
    for (size_t i = 0; sections[i] != NULL; i++) {
        if (len == strlen(sections[i]) &&
            starts_with_section(sections[i], id, len)) {
            return true;
        }
    }
    return false;
}

/**
 * @brief Check if identifier is "nil" (special macro)
 */
static inline bool is_nil(const char *id, size_t len)
{
    return strequal("nil", id, len);
}

/**
 * @brief Check if identifier is legacy patch macro (patchN where N is digits)
 *
 * These are handled by the grammar's patch_legacy_token rule.
 */
static inline bool is_patch_legacy(const char *id, size_t len)
{
    if (len < 6) { /* "patch" + at least one digit */
        return false;
    }
    if (strncmp(id, "patch", 5) != 0) {
        return false;
    }
    /* Check remaining chars are all digits */
    for (size_t i = 5; i < len; i++) {
        if (id[i] < '0' || id[i] > '9') {
            return false;
        }
    }
    return true;
}

/**
 * @brief Check if a string matches any keyword in an array
 *
 * @param str The string to check
 * @param len Length of the string
 * @param keywords NULL-terminated array of keywords
 * @return true if str matches a keyword, false otherwise
 */
static bool
matches_keyword_array(const char *str, size_t len, const char *const *keywords)
{
    for (const char *const *kw = keywords; *kw != NULL; kw++) {
        size_t kw_len = strlen(*kw);
        if (len == kw_len && strncmp(str, *kw, len) == 0) {
            return true;
        }
    }
    return false;
}

/**
 * @brief Check if a string is a macro that expands to %if
 *
 * ALT Linux defines them on top of %if: "%if_enabled static" checks a build
 * option, and "%ifdef name" checks a macro. The grammar reads them like %if,
 * with the name as the condition. openSUSE has "%ifpython2", which takes none.
 */
static bool is_if_macro(const char *str, size_t len)
{
    static const char *const keywords[] = {
        "if_enabled",
        "if_disabled",
        "if_with",
        "if_without",
        "ifdef",
        "ifndef",
        "if_feature",
        "if_notfeature",
        "if_xfce4_need_exo",
        "if_xfce4_wayland_support",
        "ifpython2",
        "ifpython3",
        NULL,
    };

    if (matches_keyword_array(str, len, keywords)) {
        return true;
    }

    /* Comparisons of versions: %ifver_gteq, %Nif_ver_lt, %qbIF_ver_gteq */
    static const char *const comparisons[] = {
        "ver_eq",
        "ver_not_eq",
        "ver_gt",
        "ver_gteq",
        "ver_lt",
        "ver_lteq",
        NULL,
    };

    if (len > MAX_ALT_IF_LENGTH) {
        return false;
    }
    for (const char *const *kw = comparisons; *kw != NULL; kw++) {
        size_t kw_len = strlen(*kw);
        if (len < kw_len + 2 || strncmp(&str[len - kw_len], *kw, kw_len) != 0) {
            continue;
        }
        size_t end = len - kw_len;
        if (end > 2 && str[end - 1] == '_') {
            end--;
        }
        /* %gifver_gt is another name */
        if (strncmp(&str[end - 2], "IF", 2) == 0 ||
            (strncmp(&str[end - 2], "if", 2) == 0 &&
             (end == 2 || str[end - 3] < 'a' || str[end - 3] > 'z'))) {
            return true;
        }
    }
    return false;
}

/**
 * @brief Check if a string matches a scriptlet keyword
 */
static bool is_scriptlet_keyword(const char *str, size_t len)
{
    return matches_section_array(str, len, SCRIPTLET_KEYWORDS);
}

/**
 * @brief Check if a string matches a subsection keyword
 */
static bool is_subsection_keyword(const char *str, size_t len)
{
    return matches_section_array(str, len, SUBSECTION_KEYWORDS);
}

/**
 * @brief Check if a string matches any section keyword
 */
static bool is_section_keyword(const char *str, size_t len)
{
    return is_subsection_keyword(str, len) || is_scriptlet_keyword(str, len) ||
           is_files(str, len);
}

/**
 * @brief Check if a string matches an RPM keyword (either regular or section)
 *
 * @param str The string to check
 * @param len Length of the string
 * @return true if str is a keyword, false otherwise
 */
static bool is_keyword(const char *str, size_t len)
{
    return matches_keyword_array(str, len, KEYWORDS) ||
           matches_section_array(str, len, SUBSECTION_KEYWORDS) ||
           matches_section_array(str, len, SCRIPTLET_KEYWORDS) ||
           is_files(str, len);
}

/**
 * @brief Check if a string matches a files directive keyword
 */
static bool is_files_keyword(const char *str, size_t len)
{
    return matches_keyword_array(str, len, FILES_KEYWORDS);
}

/**
 * @brief Advances the lexer to the next character
 * @param lexer The Tree-sitter lexer instance
 */
static inline void advance(TSLexer *lexer)
{
    lexer->advance(lexer, false);
}

/* ========================================================================== */
/* CONTENT SCANNERS                                                           */
/* ========================================================================== */

/**
 * @brief Scans raw content inside %{expand:...} with balanced braces
 *
 * This function reads characters until it finds:
 * - The closing } at depth 0 (end of expand macro)
 * - A % character (potential macro start - let grammar handle it)
 *
 * It tracks brace nesting depth to handle content like:
 *   %{expand: return {0:0, 11:+1}[c] }
 * When braces hold a macro, the content ends before them: the grammar matches
 * them, as the scanner does not know the depth after the macro.
 *
 * By stopping at %, macros inside expand content will be parsed
 * by the grammar and properly highlighted.
 *
 * @param lexer The Tree-sitter lexer instance
 * @return true if content was successfully scanned, false otherwise
 */
static bool scan_expand_content(TSLexer *lexer)
{
    int32_t brace_depth = 0;
    /* Whether there is content before the first unclosed brace */
    bool has_content = false;

    while (!lexer->eof(lexer)) {
        switch (lexer->lookahead) {
        case '%':
            advance(lexer);
            if (lexer->eof(lexer)) {
                /* Trailing % at EOF - include it */
                if (brace_depth == 0) {
                    lexer->mark_end(lexer);
                    has_content = true;
                }
                goto done;
            }

            switch (lexer->lookahead) {
            case '%':
            case '#':
            case '*':
                /* %%, %#, %* - consume as content (escaped or special macro) */
                /* These will be re-evaluated after expand */
                advance(lexer);
                if (brace_depth == 0) {
                    lexer->mark_end(lexer);
                    has_content = true;
                }
                continue;
            case '{':
                /* %{ - real macro expansion, stop BEFORE the % */
                /* The token ends at its last mark, before the % */
                goto done;
            case '0':
            case '1':
            case '2':
            case '3':
            case '4':
            case '5':
            case '6':
            case '7':
            case '8':
            case '9':
                /* %0-%9 - positional arg, consume as content */
                while (is_digit(lexer->lookahead)) {
                    advance(lexer);
                }
                if (brace_depth == 0) {
                    lexer->mark_end(lexer);
                    has_content = true;
                }
                continue;
            default:
                /* Other % sequences - include % and continue */
                if (brace_depth == 0) {
                    lexer->mark_end(lexer);
                    has_content = true;
                }
                continue;
            }
        case '{':
            /* Nested opening brace - track depth */
            brace_depth++;
            advance(lexer);
            continue;
        case '}':
            if (brace_depth == 0) {
                /* This is the closing brace of %{expand:...} */
                /* Don't consume it - let the grammar handle it */
                goto done;
            }
            /* Closing a nested brace */
            brace_depth--;
            advance(lexer);
            if (brace_depth == 0) {
                lexer->mark_end(lexer);
                has_content = true;
            }
            continue;
        default:
            /* Any other character is part of the content */
            advance(lexer);
            if (brace_depth == 0) {
                lexer->mark_end(lexer);
                has_content = true;
            }
            continue;
        }
    }

done:

    /* Note: mark_end is called inline after consuming each character/sequence.
     * This ensures we don't overwrite the mark set before %{ when we break. */

    return has_content;
}

/**
 * @brief Check if the closing parenthesis of a %(...) follows
 */
static bool shell_closes(TSLexer *lexer)
{
    uint32_t depth = 0;

    for (; !lexer->eof(lexer); advance(lexer)) {
        if (lexer->lookahead == '(') {
            depth++;
        } else if (lexer->lookahead == ')' && depth-- == 0) {
            return true;
        }
    }
    return false;
}

/**
 * @brief Scans raw content inside %(...) with balanced parentheses
 *
 * This function reads characters until it finds:
 * - The closing ) at depth 0 (end of shell macro)
 * - A % character (potential macro start - let grammar handle it)
 *
 * It tracks parenthesis nesting depth to handle content like:
 *   %(test $(echo hello) = hello && echo success)
 * When parentheses hold a macro, the content ends before them, like in
 * scan_expand_content().
 *
 * The content also ends before a section at the start of a line. A command can
 * print sections, so the next content starts with this section when the closing
 * parenthesis follows. Otherwise, the command is unfinished: the next token is
 * an empty line end, for the parser to insert the parenthesis before it.
 *
 * By stopping at %, macros inside shell content will be parsed
 * by the grammar and properly highlighted.
 *
 * @param lexer The Tree-sitter lexer instance
 * @return true if content was successfully scanned, false otherwise
 */
static bool scan_shell_content(struct Scanner *scanner, TSLexer *lexer)
{
    int32_t paren_depth = 0;
    /* Whether there is content before the first unclosed parenthesis */
    bool has_content = false;
    bool next_line_start =
        lexer->lookahead == '%' && lexer->get_column(lexer) == 0;

    while (!lexer->eof(lexer)) {
        bool line_start = next_line_start;
        next_line_start = lexer->lookahead == '\n';
        switch (lexer->lookahead) {
        case '%':
            advance(lexer);
            if (lexer->eof(lexer)) {
                /* Trailing % at EOF - include it as content */
                if (paren_depth == 0) {
                    lexer->mark_end(lexer);
                    has_content = true;
                }
                goto done;
            }
            /* rpm reads no section and no definition in a command */
            if (is_identifier_start(lexer->lookahead)) {
                char keyword[32];
                size_t len = 0;
                while (is_identifier_char(lexer->lookahead)) {
                    if (len < sizeof(keyword)) {
                        keyword[len++] = (char)lexer->lookahead;
                    }
                    advance(lexer);
                }
                if (!is_keyword(keyword, len)) {
                    goto done;
                }
                if (line_start && is_section_keyword(keyword, len) &&
                    (is_space(lexer->lookahead) || lexer->eof(lexer))) {
                    if (has_content || paren_depth > 0) {
                        scanner->shell_unclosed =
                            paren_depth == 0 && !shell_closes(lexer);
                        goto done;
                    }
                    lexer->mark_end(lexer);
                    return shell_closes(lexer);
                }
                if (paren_depth == 0) {
                    lexer->mark_end(lexer);
                    has_content = true;
                }
                continue;
            }
            /* Check if what follows can start a valid macro */
            if (is_macro_start(lexer->lookahead)) {
                /* Real macro start - stop BEFORE the % */
                /* The token ends at its last mark, before the % */
                goto done;
            }
            /* Not a valid macro start (e.g., %. in ${var%.*}) */
            /* Include % as shell content and continue */
            if (paren_depth == 0) {
                lexer->mark_end(lexer);
                has_content = true;
            }
            continue;
        case '(':
            /* Nested opening paren - track depth */
            paren_depth++;
            advance(lexer);
            continue;
        case ')':
            if (paren_depth == 0) {
                /* This is the closing paren of %(...) */
                /* Don't consume it - let the grammar handle it */
                goto done;
            }
            /* Closing a nested paren */
            paren_depth--;
            advance(lexer);
            if (paren_depth == 0) {
                lexer->mark_end(lexer);
                has_content = true;
            }
            continue;
        default:
            /* Any other character is part of the content */
            advance(lexer);
            if (paren_depth == 0) {
                lexer->mark_end(lexer);
                has_content = true;
            }
            continue;
        }
    }

done:
    return has_content;
}

/* ========================================================================== */
/* TOKEN SCANNERS                                                             */
/* ========================================================================== */

/** The sections that keep the lines after the conditional they end in */
enum LineOwner {
    OWNER_OTHER,
    OWNER_PACKAGE,
    OWNER_DESCRIPTION, /* Only when text follows the conditional */
    OWNER_FILES
};

static enum LineOwner line_owner(const char *id, size_t len)
{
    if (is_files(id, len)) {
        return OWNER_FILES;
    }
    if (len == 7 && starts_with_section("package", id, len)) {
        return OWNER_PACKAGE;
    }
    if (len == 11 && starts_with_section("description", id, len)) {
        return OWNER_DESCRIPTION;
    }
    return OWNER_OTHER;
}

/** The section around a conditional */
enum Around { AROUND_OTHER, AROUND_DESCRIPTION, AROUND_SCRIPT };

/**
 * @brief Check if the grammar reads a section inside a conditional of another
 *
 * It reads the tags of a %package and the files of a %files only outside of
 * the other section. A %description only holds other descriptions.
 */
static bool can_hold(enum Around around, enum LineOwner owner)
{
    return owner == OWNER_DESCRIPTION ||
           (owner == OWNER_OTHER && around == AROUND_SCRIPT);
}

static bool text_follows(TSLexer *lexer);

/** Function pointer type for keyword checking */
typedef bool (*keyword_checker_fn)(const char *, size_t);

/** Whether the name of a section can end here */
static bool ends_name(TSLexer *lexer)
{
    return is_space(lexer->lookahead) || lexer->eof(lexer);
}

/**
 * @brief Lookahead to check if %if body contains matching keywords
 *
 * Scans ahead until %endif, looking for keywords that match the checker.
 * Tracks conditional nesting to find the matching %endif.
 *
 * @param lexer The Tree-sitter lexer (position will be restored)
 * @param checker Function to check if a keyword matches
 * @param nestable If not NULL, a matching keyword that it also matches is
 *        ignored after a line of script content: its section then starts
 *        inside the conditional. Comments, %dnl, macro definitions and
 *        conditionals are not script content.
 * @return true if the body contains matching keywords, false otherwise
 */
static bool conditional_body_has_keyword(TSLexer *lexer,
                                         keyword_checker_fn checker,
                                         keyword_checker_fn nestable,
                                         int32_t *depth,
                                         enum LineOwner *owner)
{
    /* Track nesting depth of conditionals */
    int32_t nesting = 1; /* We're already inside one %if */
    int32_t lines_scanned = 0;
    bool at_line_start = true;
    bool indented = false; /* rpm reads no section after blanks */
    bool after_script = false;

    /* Scan character by character, looking for matching keywords */
    while (!lexer->eof(lexer) && lines_scanned < MAX_LOOKAHEAD_LINES) {
        int32_t c = lexer->lookahead;

        if (c == '\r' || c == '\n') {
            /* Newline - next character is at line start */
            lexer->advance(lexer, false);
            if (c == '\r' && lexer->lookahead == '\n') {
                lexer->advance(lexer, false);
            }
            at_line_start = true;
            indented = false;
            lines_scanned++;
            continue;
        }

        if (c == ' ' || c == '\t') {
            /* Whitespace at line start - still at line start */
            indented = true;
            lexer->advance(lexer, false);
            continue;
        }

        /* A line that starts with neither % nor # is script content */
        if (at_line_start && lines_scanned > 0 && c != '%' && c != '#') {
            after_script = true;
        }

        if (c == '%' && at_line_start) {
            /* Potential keyword at line start */
            lexer->advance(lexer, false);

            /* Buffer the identifier */
            char id_buf[32];
            size_t id_len = 0;

            while (is_identifier_char(lexer->lookahead) &&
                   id_len < sizeof(id_buf) - 1) {
                id_buf[id_len++] = (char)lexer->lookahead;
                lexer->advance(lexer, false);
            }
            id_buf[id_len] = '\0';

            if (id_len > 0) {
                /* Check for %endif (end of conditional) */
                if (strequal("endif", id_buf, id_len)) {
                    nesting--;
                    if (nesting == 0) {
                        /* Found matching %endif - no matching keywords found */
                        return false;
                    }
                }
                /* Check for nested %if/%ifarch/%ifos */
                else if (strequal("if", id_buf, id_len) ||
                         strequal("ifarch", id_buf, id_len) ||
                         strequal("ifnarch", id_buf, id_len) ||
                         strequal("ifos", id_buf, id_len) ||
                         strequal("ifnos", id_buf, id_len) ||
                         is_if_macro(id_buf, id_len)) {
                    nesting++;
                }
                /* Check using the provided checker function */
                else if (!indented && ends_name(lexer) &&
                         checker(id_buf, id_len) &&
                         !(after_script && nestable &&
                           nestable(id_buf, id_len))) {
                    *depth = nesting;
                    *owner = line_owner(id_buf, id_len);
                    return true;
                }
                /* Any other macro is script content */
                else if (lines_scanned > 0 &&
                         !strequal("else", id_buf, id_len) &&
                         !strequal("elif", id_buf, id_len) &&
                         !strequal("elifarch", id_buf, id_len) &&
                         !strequal("elifos", id_buf, id_len) &&
                         !strequal("dnl", id_buf, id_len) &&
                         !strequal("global", id_buf, id_len) &&
                         !strequal("define", id_buf, id_len) &&
                         !strequal("undefine", id_buf, id_len)) {
                    after_script = true;
                }
            }
            /* A macro like %{name} or %(cmd) is script content */
            else if (lines_scanned > 0) {
                after_script = true;
            }
            at_line_start = false;
        } else {
            /* Other character - not at line start anymore */
            at_line_start = false;
            lexer->advance(lexer, false);
        }
    }

    /* Reached EOF or max lines without finding matching keyword */
    return false;
}

/**
 * @brief Check if the current section goes on after a conditional
 *
 * A section that starts in a conditional can end with it:
 *
 *   %description
 *   %if %{with python}
 *   %description python
 *   %endif
 *   This text is in one of the descriptions.
 *
 * The scan starts after the name of a section of the conditional. The section
 * does not go on when the conditional holds a section that it can't hold.
 *
 * @param lexer The lexer
 * @param nesting The depth of the conditionals at this position
 * @param around The section around the conditional
 * @param owner This section. Set to the last section of the conditional.
 */
static bool text_follows_conditional(TSLexer *lexer,
                                     int32_t nesting,
                                     enum Around around,
                                     enum LineOwner *owner)
{
    bool follows = can_hold(around, *owner);
    for (int32_t lines = 0; lines < MAX_LOOKAHEAD_LINES; lines++) {
        while (!lexer->eof(lexer) && lexer->lookahead != '\n') {
            advance(lexer);
        }
        bool indented = false;
        while (is_space(lexer->lookahead)) {
            indented = lexer->lookahead != '\n';
            advance(lexer);
        }
        if (lexer->eof(lexer)) {
            break;
        }
        if (lexer->lookahead != '%') {
            if (nesting == 0 && lexer->lookahead != '#') {
                return follows;
            }
            continue;
        }
        advance(lexer);
        /* %{__make} check, but not %{?scl:...}, which can hold sections */
        if (nesting == 0 && lexer->lookahead == '{') {
            advance(lexer);
            if (is_identifier_start(lexer->lookahead)) {
                return follows;
            }
            break;
        }
        char keyword[32] = {0};
        size_t len = 0;
        while (is_identifier_char(lexer->lookahead)) {
            if (len < sizeof(keyword)) {
                keyword[len++] = (char)lexer->lookahead;
            }
            advance(lexer);
        }
        /* %__make check, or a macro with other text after it */
        if (nesting == 0) {
            if (len > 0 && !is_keyword(keyword, len) &&
                !is_if_macro(keyword, len) &&
                (strncmp(keyword, "__", 2) == 0 || text_follows(lexer))) {
                return follows;
            }
            break;
        }
        if (strequal("endif", keyword, len)) {
            nesting--;
        } else if (strequal("if", keyword, len) ||
                   strequal("ifarch", keyword, len) ||
                   strequal("ifnarch", keyword, len) ||
                   strequal("ifos", keyword, len) ||
                   strequal("ifnos", keyword, len) ||
                   is_if_macro(keyword, len)) {
            nesting++;
        } else if (!indented && ends_name(lexer) &&
                   is_section_keyword(keyword, len)) {
            *owner = line_owner(keyword, len);
            follows = follows && can_hold(around, *owner);
        }
    }
    if (*owner == OWNER_DESCRIPTION) {
        *owner = OWNER_OTHER;
    }
    return false;
}

/**
 * @brief Check if a conditional body has a section that ends with it
 */
static bool conditional_body_has_section(TSLexer *lexer,
                                         keyword_checker_fn nestable,
                                         enum Around around,
                                         enum LineOwner *owner)
{
    int32_t depth;
    return conditional_body_has_keyword(lexer,
                                        is_section_keyword,
                                        nestable,
                                        &depth,
                                        owner) &&
           !(text_follows_conditional(lexer, depth, around, owner) &&
             around != AROUND_OTHER);
}

/**
 * @brief Check if a string matches a section keyword other than files
 */
static bool is_other_section_keyword(const char *str, size_t len)
{
    return is_scriptlet_keyword(str, len) || is_subsection_keyword(str, len);
}

/**
 * @brief Lookahead to check if %if body contains non-files section keywords
 *
 * Used inside %files sections to determine if a conditional should exit
 * files context. %files can contain nested %files but not scriptlets or
 * subsections like %package and %description.
 */
static bool conditional_body_has_other_section(TSLexer *lexer,
                                               enum LineOwner *owner)
{
    int32_t depth;
    return conditional_body_has_keyword(lexer,
                                        is_other_section_keyword,
                                        NULL,
                                        &depth,
                                        owner) &&
           (text_follows_conditional(lexer, depth, AROUND_OTHER, owner), true);
}

/**
 * @brief Scans macro content after the % prefix
 *
 * This function handles the content after % in macro expansions.
 * The grammar is responsible for matching the % prefix, then calls
 * the scanner to match the rest:
 * - % (second %) for escaped percent - returns ESCAPED_PERCENT
 * - !name for negated macro - returns NEGATED_MACRO
 * - name for simple macro - returns SIMPLE_MACRO
 * - *, **, #, 0-9, nil for special macros - returns SPECIAL_MACRO
 *
 * @param lexer The Tree-sitter lexer instance
 * @param valid_symbols Array indicating which token types are valid
 * @return true if a macro token was matched, false otherwise
 */
static bool scan_macro(TSLexer *lexer, const bool *valid_symbols)
{
    int32_t c = lexer->lookahead;

    /* Mark potential token start */
    lexer->mark_end(lexer);

    switch (c) {
    case '%':
        /* Second % for escaped percent (%%) */
        if (valid_symbols[ESCAPED_PERCENT]) {
            advance(lexer);
            lexer->mark_end(lexer);
            lexer->result_symbol = ESCAPED_PERCENT;
            return true;
        }
        return false;

    case '!':
        /* !name for negated macro */
        if (!valid_symbols[NEGATED_MACRO]) {
            return false;
        }
        advance(lexer);
        /* Check for !? which is conditional, not negated macro */
        if (lexer->lookahead == '?') {
            return false;
        }
        /* Must be followed by identifier */
        if (!is_identifier_start(lexer->lookahead)) {
            return false;
        }
        /* Consume identifier */
        while (is_identifier_char(lexer->lookahead)) {
            advance(lexer);
        }
        lexer->mark_end(lexer);
        lexer->result_symbol = NEGATED_MACRO;
        return true;

    case '*':
        /* * or ** for special macro */
        if (!valid_symbols[SPECIAL_MACRO]) {
            return false;
        }
        advance(lexer);
        if (lexer->lookahead == '*') {
            advance(lexer); /* ** */
        }
        lexer->mark_end(lexer);
        lexer->result_symbol = SPECIAL_MACRO;
        return true;

    case '#':
        /* # for argument count */
        if (!valid_symbols[SPECIAL_MACRO]) {
            return false;
        }
        advance(lexer);
        lexer->mark_end(lexer);
        lexer->result_symbol = SPECIAL_MACRO;
        return true;

    default:
        /* Check for 0-9 (positional args) */
        if (is_digit(c)) {
            if (!valid_symbols[SPECIAL_MACRO]) {
                return false;
            }
            /* Consume all digits */
            while (is_digit(lexer->lookahead)) {
                advance(lexer);
            }
            lexer->mark_end(lexer);
            lexer->result_symbol = SPECIAL_MACRO;
            return true;
        }

        /* Check for identifier (simple macro) */
        if (is_identifier_start(c)) {
            if (!valid_symbols[SIMPLE_MACRO]) {
                return false;
            }

            /* Buffer the identifier to check for keywords */
            char id_buf[64];
            size_t id_len = 0;

            /* Consume identifier while buffering */
            while (is_identifier_char(lexer->lookahead) &&
                   id_len < sizeof(id_buf) - 1) {
                id_buf[id_len++] = (char)lexer->lookahead;
                advance(lexer);
            }
            /* Consume any remaining chars if buffer was too small */
            while (is_identifier_char(lexer->lookahead)) {
                advance(lexer);
                id_len++;
            }
            id_buf[id_len < sizeof(id_buf) ? id_len : sizeof(id_buf) - 1] =
                '\0';

            /*
             * Check if it's a keyword, or legacy patch syntax (patchN) - let
             * grammar handle those that have a meaning everywhere
             */
            if (is_keyword(id_buf, id_len) || is_patch_legacy(id_buf, id_len)) {
                if (!valid_symbols[KEYWORD_MACRO] ||
                    !(is_section_keyword(id_buf, id_len) ||
                      strncmp(id_buf, "patch", 5) == 0 ||
                      strequal("setup", id_buf, id_len) ||
                      strequal("autosetup", id_buf, id_len) ||
                      strequal("autopatch", id_buf, id_len))) {
                    return false;
                }
                lexer->mark_end(lexer);
                lexer->result_symbol = KEYWORD_MACRO;
                return true;
            }

            /* Check if it's "nil" - special macro, not simple macro */
            if (is_nil(id_buf, id_len)) {
                if (valid_symbols[SPECIAL_MACRO]) {
                    lexer->mark_end(lexer);
                    lexer->result_symbol = SPECIAL_MACRO;
                    return true;
                }
                return false;
            }

            lexer->mark_end(lexer);
            lexer->result_symbol = SIMPLE_MACRO;
            return true;
        }

        /* Not a recognized macro pattern */
        return false;
    }
}

/**
 * @brief Check for section keywords with caching
 *
 * Uses cached result if available, otherwise performs lookahead and caches.
 */
static bool conditional_body_has_section_cached(struct Scanner *scanner,
                                                TSLexer *lexer,
                                                keyword_checker_fn nestable,
                                                enum Around around,
                                                enum LineOwner *owner)
{
    if (scanner->lookahead_cache_valid) {
        return scanner->lookahead_has_section;
    }

    bool result = conditional_body_has_section(lexer, nestable, around, owner);
    scanner->lookahead_cache_valid = true;
    scanner->lookahead_has_section = result;
    return result;
}

/**
 * @brief Context-specific tokens for a conditional keyword
 *
 * Groups the tokens and validity flags for all 4 context types.
 * This reduces the number of variables and makes the code clearer.
 */
struct CondTokens {
    enum TokenType top; /**< Top-level token */
    enum TokenType
        subsection; /**< Subsection token (description, package, etc.) */
    enum TokenType scriptlet; /**< Scriptlet token */
    enum TokenType files;     /**< Files section token */
    bool top_valid;          /**< Top-level token is valid in current context */
    bool subsection_valid;   /**< Subsection token is valid */
    bool scriptlet_valid;    /**< Scriptlet token is valid */
    bool files_valid;        /**< Files token is valid */
    enum Around around;      /* The section that holds the conditional */
    bool files_ending_valid; /* The FILES_ENDING token is valid */
    bool description_ending_valid; /* The DESCRIPTION_ENDING token is valid */
};

/**
 * @brief Conditional keyword definition for table-driven lookup
 */
struct CondKeyword {
    const char *name;            /**< Keyword name (e.g., "if", "ifarch") */
    enum TokenType top;          /**< Top-level token for this keyword */
    enum TokenType subsection;   /**< Subsection token for this keyword */
    enum TokenType scriptlet;    /**< Scriptlet token for this keyword */
    enum TokenType files;        /**< Files token for this keyword */
    enum TokenType files_ending; /**< Token when it ends in a %files */
    enum TokenType
        description_ending; /**< Token when it ends in a %description */
};

/**
 * @brief Table of conditional keywords and their tokens
 */
static const struct CondKeyword COND_KEYWORDS[] = {
    {"if",
     TOP_LEVEL_IF,
     SUBSECTION_IF,
     SCRIPTLET_IF,
     FILES_IF,
     FILES_ENDING_IF,
     DESCRIPTION_ENDING_IF},
    {"ifarch",
     TOP_LEVEL_IFARCH,
     SUBSECTION_IFARCH,
     SCRIPTLET_IFARCH,
     FILES_IFARCH,
     FILES_ENDING_IFARCH,
     DESCRIPTION_ENDING_IFARCH},
    {"ifnarch",
     TOP_LEVEL_IFNARCH,
     SUBSECTION_IFNARCH,
     SCRIPTLET_IFNARCH,
     FILES_IFNARCH,
     FILES_ENDING_IFNARCH,
     DESCRIPTION_ENDING_IFNARCH},
    {"ifos",
     TOP_LEVEL_IFOS,
     SUBSECTION_IFOS,
     SCRIPTLET_IFOS,
     FILES_IFOS,
     FILES_ENDING_IFOS,
     DESCRIPTION_ENDING_IFOS},
    {"ifnos",
     TOP_LEVEL_IFNOS,
     SUBSECTION_IFNOS,
     SCRIPTLET_IFNOS,
     FILES_IFNOS,
     FILES_ENDING_IFNOS,
     DESCRIPTION_ENDING_IFNOS},
};
#define NUM_COND_KEYWORDS ARRAY_SIZE(COND_KEYWORDS)

/**
 * @brief Select which context token to emit
 *
 * Priority order:
 * 1. Files context - always wins (can handle nested sections)
 * 2. Exclusive context - only one of subsection/scriptlet/top is valid
 * 3. Ambiguous (top + other) - use lookahead to decide
 *
 * @param scanner Scanner state for caching
 * @param lexer Lexer for lookahead
 * @param ctx Context tokens and validity
 * @param owner Set to the last section of a top-level conditional
 * @return The token to emit
 */
static enum TokenType
select_conditional_token_type(struct Scanner *scanner,
                              TSLexer *lexer,
                              const struct CondTokens *ctx,
                              enum LineOwner *owner)
{
    /*
     * Files context with top-level also valid - use lookahead
     *
     * When both files_valid and top_valid are true, we need to check
     * if the conditional body contains section keywords other than
     * %files: scriptlets (like %pre, %post) or subsections (like %package,
     * %description). If it does, we should use top_level_if to allow the
     * section to be parsed correctly, not files_if which would try to
     * parse %pre or %package as a file path.
     *
     * Note: We do not check for %files, because nested %files sections ARE
     * valid inside files conditionals (e.g., %if %{with x} ... %files
     * subpkg ... %endif).
     */
    if (ctx->files_valid && ctx->top_valid) {
        if (conditional_body_has_other_section(lexer, owner)) {
            /* Body contains another section - use top-level */
            return ctx->top;
        }
        /* Body only contains files content - use files context */
        return ctx->files;
    }

    /* Only files context is valid */
    if (ctx->files_valid) {
        return ctx->files;
    }

    /* Only subsection is valid */
    if (ctx->subsection_valid && !ctx->top_valid && !ctx->scriptlet_valid) {
        return ctx->subsection;
    }

    /* Only scriptlet is valid */
    if (ctx->scriptlet_valid && !ctx->top_valid && !ctx->subsection_valid) {
        scanner->lookahead_cache_valid = false;
        return ctx->scriptlet;
    }

    /* Only top-level is valid */
    if (ctx->top_valid && !ctx->subsection_valid && !ctx->scriptlet_valid) {
        scanner->lookahead_cache_valid = false;
        if (ctx->files_ending_valid || ctx->description_ending_valid) {
            conditional_body_has_section(lexer, NULL, AROUND_OTHER, owner);
        }
        return ctx->top;
    }

    /* Ambiguous: top + subsection or top + scriptlet - use lookahead */
    if (ctx->top_valid && (ctx->subsection_valid || ctx->scriptlet_valid)) {
        /*
         * In a scriptlet, the scriptlet sections may start in the
         * conditional after script lines, like %generate_buildrequires in
         * the %else of a %prep
         */
        bool has_section = conditional_body_has_section_cached(
            scanner,
            lexer,
            ctx->scriptlet_valid && !ctx->subsection_valid
                ? is_scriptlet_keyword
                : NULL,
            ctx->around,
            owner);
        /* Invalidate cache for next conditional */
        scanner->lookahead_cache_valid = false;
        if (has_section) {
            /* Body contains sections - use top-level */
            return ctx->top;
        }
        /* Body doesn't contain sections - use context-specific token */
        return ctx->subsection_valid ? ctx->subsection : ctx->scriptlet;
    }

    /* Fallback */
    if (ctx->subsection_valid) {
        return ctx->subsection;
    }
    if (ctx->scriptlet_valid) {
        return ctx->scriptlet;
    }
    return ctx->top;
}

/**
 * @brief Check if any conditional token is valid in the current context
 *
 * @param valid_symbols Array indicating which token types are valid
 * @return true if at least one conditional token is valid
 */
static bool any_conditional_valid(const bool *valid_symbols)
{
    for (size_t i = 0; i < NUM_COND_KEYWORDS; i++) {
        const struct CondKeyword *kw = &COND_KEYWORDS[i];
        if (valid_symbols[kw->top] || valid_symbols[kw->subsection] ||
            valid_symbols[kw->scriptlet] || valid_symbols[kw->files]) {
            return true;
        }
    }
    return false;
}

/* ========================================================================== */
/* SCRIPTLET SECTION SCAN LOGIC                                               */
/* ========================================================================== */

/**
 * @brief Check if any scriptlet section token is valid
 */
static inline bool any_section_token_valid(const bool *valid_symbols)
{
    return valid_symbols[SECTION_PREP] ||
           valid_symbols[SECTION_GENERATE_BUILDREQUIRES] ||
           valid_symbols[SECTION_CONF] || valid_symbols[SECTION_BUILD] ||
           valid_symbols[SECTION_INSTALL] || valid_symbols[SECTION_CHECK] ||
           valid_symbols[SECTION_CLEAN];
}

/**
 * @brief Check if we're inside a scriptlet context
 *
 * Returns true if any scriptlet-specific conditional token is valid,
 * indicating we're inside a scriptlet section like %build, %install, etc.
 * In scriptlet context, parametric macros should NOT match because we
 * want shell semantics (macros expand inline, rest is shell arguments).
 */
static inline bool in_scriptlet_context(const bool *valid_symbols)
{
    return valid_symbols[SCRIPTLET_IF] || valid_symbols[SCRIPTLET_IFARCH] ||
           valid_symbols[SCRIPTLET_IFNARCH] || valid_symbols[SCRIPTLET_IFOS] ||
           valid_symbols[SCRIPTLET_IFNOS];
}

/**
 * @brief Scriptlet section keyword to token mapping
 */
struct SectionKeyword {
    const char *name;
    size_t len;
    enum TokenType token;
};

static const struct SectionKeyword SECTION_KEYWORDS_MAP[] = {
    {"prep", 4, SECTION_PREP},
    {"generate_buildrequires", 22, SECTION_GENERATE_BUILDREQUIRES},
    {"conf", 4, SECTION_CONF},
    {"build", 5, SECTION_BUILD},
    {"install", 7, SECTION_INSTALL},
    {"check", 5, SECTION_CHECK},
    {"clean", 5, SECTION_CLEAN},
    {NULL, 0, 0} /* End marker */
};

/**
 * @brief Look up a section keyword and return its token type
 *
 * @param id The identifier to look up
 * @param len Length of the identifier
 * @return Pointer to matching SectionKeyword, or NULL if not found
 */
static const struct SectionKeyword *lookup_section_keyword(const char *id,
                                                           size_t len)
{
    for (const struct SectionKeyword *kw = SECTION_KEYWORDS_MAP;
         kw->name != NULL;
         kw++) {
        if (len == kw->len && starts_with_section(kw->name, id, len)) {
            return kw;
        }
    }
    return NULL;
}

/**
 * @brief Check if a macro name only starts like a keyword, like post_service
 *
 * The lexer reads the % and the name of these sections as one token, which
 * also matches the start of a longer name. The same goes for the other
 * keywords, like %else and %dnl. The sections of SECTION_KEYWORDS don't have
 * this problem: the scanner reads their whole name.
 */
static bool starts_like_keyword(const char *str, size_t len)
{
    static const char *const others[] = {"files", "verify", NULL};
    const char *const *const lists[] = {SCRIPTLET_KEYWORDS,
                                        SUBSECTION_KEYWORDS,
                                        others};
    bool starts = false;

    for (size_t i = 0; i < ARRAY_SIZE(lists); i++) {
        for (const char *const *kw = lists[i]; *kw != NULL; kw++) {
            size_t kw_len = strlen(*kw);
            if (!starts_with_section(*kw, str, len)) {
                continue;
            }
            if (len == kw_len) {
                return false;
            }
            starts |= lookup_section_keyword(*kw, kw_len) == NULL;
        }
    }
    for (const char *const *kw = KEYWORDS; *kw != NULL; kw++) {
        size_t kw_len = strlen(*kw);
        if (len >= kw_len && strncmp(str, *kw, kw_len) == 0) {
            if (len == kw_len) {
                return false;
            }
            starts = true;
        }
    }
    return starts;
}

/* ========================================================================== */
/* MAIN SCAN LOGIC                                                            */
/* ========================================================================== */

/**
 * @brief Check if identifier is a conditional keyword
 */
static bool is_cond_keyword(const char *id, size_t len)
{
    for (size_t i = 0; i < NUM_COND_KEYWORDS; i++) {
        if (strequal(COND_KEYWORDS[i].name, id, len)) {
            return true;
        }
    }
    return is_if_macro(id, len);
}

/**
 * @brief Try to match a conditional keyword token
 *
 * @param scanner The scanner state
 * @param lexer The lexer
 * @param valid_symbols Valid token types
 * @param keyword The keyword that was peeked
 * @param keyword_len Length of the keyword
 * @return true if a conditional token was matched
 */
static bool try_scan_conditional(struct Scanner *scanner,
                                 TSLexer *lexer,
                                 const bool *valid_symbols,
                                 const char *keyword,
                                 size_t keyword_len)
{
    bool no_condition =
        strequal("ifpython2", keyword, keyword_len) ||
        strequal("ifpython3", keyword, keyword_len) ||
        strequal("if_xfce4_need_exo", keyword, keyword_len) ||
        strequal("if_xfce4_wayland_support", keyword, keyword_len);

    if (is_if_macro(keyword, keyword_len)) {
        keyword = "if";
        keyword_len = 2;
    }

    for (size_t i = 0; i < NUM_COND_KEYWORDS; i++) {
        const struct CondKeyword *kw = &COND_KEYWORDS[i];

        if (!strequal(kw->name, keyword, keyword_len)) {
            continue;
        }

        struct CondTokens ctx = {
            .top = kw->top,
            .subsection = kw->subsection,
            .scriptlet = kw->scriptlet,
            .files = kw->files,
            .top_valid = valid_symbols[kw->top],
            .subsection_valid = valid_symbols[kw->subsection],
            .scriptlet_valid = valid_symbols[kw->scriptlet],
            .files_valid = valid_symbols[kw->files],
            .around = valid_symbols[kw->scriptlet] ? AROUND_SCRIPT
                      : valid_symbols[TEXT_MACRO_DEFINITION_START]
                          ? AROUND_DESCRIPTION
                          : AROUND_OTHER,
            .files_ending_valid = valid_symbols[kw->files_ending] &&
                                  !valid_symbols[ERROR_SENTINEL],
            .description_ending_valid = valid_symbols[kw->description_ending] &&
                                        !valid_symbols[ERROR_SENTINEL],
        };

        if (!ctx.top_valid && !ctx.subsection_valid && !ctx.scriptlet_valid &&
            !ctx.files_valid) {
            return false;
        }

        scanner->no_condition = no_condition;
        lexer->mark_end(lexer);
        enum LineOwner owner = OWNER_OTHER;
        enum TokenType token =
            select_conditional_token_type(scanner, lexer, &ctx, &owner);
        if (token == ctx.top) {
            if (owner == OWNER_FILES && ctx.files_ending_valid) {
                token = kw->files_ending;
            } else if (owner == OWNER_DESCRIPTION &&
                       ctx.description_ending_valid) {
                token = kw->description_ending;
            }
        }
        lexer->result_symbol = token;
        return true;
    }

    return false;
}

/**
 * @brief Try to match a parametric macro name token
 *
 * Parametric macros consume arguments on the same line. They are only
 * matched when allow_parametric is true (determined by caller based on
 * context - not in scriptlet sections).
 *
 * @param lexer The lexer
 * @param allow_parametric Whether parametric macros are allowed in this context
 * @param keyword The keyword that was peeked
 * @param keyword_len Length of the keyword
 * @return true if a parametric macro token was matched
 */
static bool try_scan_parametric_macro(TSLexer *lexer,
                                      bool allow_parametric,
                                      const char *keyword,
                                      size_t keyword_len)
{
    if (!allow_parametric) {
        return false;
    }

    /* Exclude reserved keywords and file directive keywords */
    if (is_keyword(keyword, keyword_len) ||
        is_files_keyword(keyword, keyword_len) ||
        is_patch_legacy(keyword, keyword_len) || is_nil(keyword, keyword_len)) {
        return false;
    }

    /* Must be followed by horizontal whitespace (arguments) */
    if (!is_horizontal_space(lexer->lookahead)) {
        return false;
    }

    lexer->mark_end(lexer);
    lexer->result_symbol = PARAMETRIC_MACRO_NAME;
    return true;
}

/**
 * @brief Scan a # that starts no comment, up to a blank or a macro
 */
static bool scan_hash(TSLexer *lexer, enum TokenType token)
{
    while (!lexer->eof(lexer) && !is_space(lexer->lookahead) &&
           lexer->lookahead != '%') {
        lexer->advance(lexer, false);
    }
    lexer->mark_end(lexer);
    lexer->result_symbol = token;
    return true;
}

/**
 * @brief Scan the end of a literal %, one that no macro can follow
 *
 * rpm keeps such a % as it is. The % must be consumed already. The token
 * ends after it.
 */
static bool scan_lone_percent(TSLexer *lexer)
{
    /* No macro starts with these characters */
    static const char literal[] = " \t\r\n.,:;/\\|&<>=)]}'\"$~+^`@?!";

    if (!lexer->eof(lexer) &&
        (lexer->lookahead > 127 || lexer->lookahead == 0 ||
         !memchr(literal, (int)lexer->lookahead, sizeof(literal)))) {
        return false;
    }
    lexer->mark_end(lexer);
    if (lexer->lookahead == '?') {
        /* A macro has a name after the ? or the ! */
        advance(lexer);
        if (lexer->lookahead == '!' || is_identifier_start(lexer->lookahead)) {
            return false;
        }
    } else if (lexer->lookahead == '!') {
        advance(lexer);
        if (lexer->lookahead == '?' || is_identifier_start(lexer->lookahead)) {
            return false;
        }
    }
    lexer->result_symbol = LONE_PERCENT;
    return true;
}

/**
 * @brief Scan a quote that no other one closes on its line
 *
 * rpm does not read the quotes, so a value can have only one: 5" disk. The
 * lines inside a macro, like in "%(foo \n bar)", count as the same line.
 */
static bool scan_lone_quote(TSLexer *lexer)
{
    int32_t depth = 0;
    int32_t lines = 0;

    advance(lexer);
    lexer->mark_end(lexer);
    while (!lexer->eof(lexer) && lines < MAX_MACRO_LINES) {
        switch (lexer->lookahead) {
        case '"':
            return false;
        case '%':
            advance(lexer);
            if (depth == 0 &&
                (lexer->lookahead == '{' || lexer->lookahead == '(' ||
                 lexer->lookahead == '[')) {
                depth = 1;
                advance(lexer);
            }
            continue;
        case '{':
        case '(':
        case '[':
            depth += depth > 0;
            break;
        case '}':
        case ')':
        case ']':
            depth -= depth > 0;
            break;
        case '\\':
            advance(lexer);
            if (lexer->lookahead == '\n' || lexer->lookahead == '\r') {
                continue;
            }
            break;
        case '\n':
            if (depth == 0) {
                goto done;
            }
            lines++;
            break;
        default:
            break;
        }
        advance(lexer);
    }

done:
    lexer->result_symbol = LONE_QUOTE;
    return true;
}

/**
 * @brief Consume '%' and read the following identifier
 *
 * Reads a percent-prefixed identifier from the lexer, consuming both the '%'
 * and the identifier characters. This is used to peek at what keyword follows
 * '%' so we can route to the correct token handler (conditional vs parametric
 * macro vs simple macro).
 *
 * Example: For input `%configure --prefix=/usr`
 *   - Consumes: `%configure`
 *   - Returns: id_buf = "configure", id_len = 9
 *   - Lexer position: at the space before `--prefix`
 *
 * Note: If the identifier is longer than buf_size, it will still be fully
 * consumed from the lexer, but id_buf will be truncated. The id_len will
 * reflect the true length.
 *
 * @param lexer The lexer (will be advanced past '%' and identifier)
 * @param id_buf Buffer to store the identifier (without '%')
 * @param buf_size Size of id_buf
 * @param[out] id_len Actual length of the identifier
 * @return true if '%' followed by a valid identifier was found
 */
static bool consume_percent_and_identifier(TSLexer *lexer,
                                           char *id_buf,
                                           size_t buf_size,
                                           size_t *id_len,
                                           bool mark_percent,
                                           bool line_end_skipped,
                                           uint32_t blanks)
{
    *id_len = 0;

    if (lexer->lookahead != '%') {
        return false;
    }

    lexer->advance(lexer, false); /* consume '%' */

    /* Only the zero-width marker before %define, %global or %undefine, at the
     * start of a line, needs the end of the token before the % */
    if (mark_percent ||
        (lexer->lookahead != 'd' && lexer->lookahead != 'g' &&
         lexer->lookahead != 'u') ||
        (!line_end_skipped && lexer->get_column(lexer) != blanks + 1)) {
        lexer->mark_end(lexer);
    }

    if (!is_identifier_start(lexer->lookahead)) {
        return false;
    }

    /* Read the identifier */
    while (is_identifier_char(lexer->lookahead) && *id_len < buf_size - 1) {
        id_buf[(*id_len)++] = (char)lexer->lookahead;
        lexer->advance(lexer, false);
    }

    /* Consume any remaining chars if buffer was too small */
    while (is_identifier_char(lexer->lookahead)) {
        lexer->advance(lexer, false);
        (*id_len)++;
    }

    id_buf[*id_len < buf_size ? *id_len : buf_size - 1] = '\0';
    return *id_len > 0;
}

/**
 * @brief Skip leading whitespace before a potential macro
 *
 * Advances the lexer past spaces and tabs. Does NOT skip newlines - those
 * are meaningful for line-based constructs and may be expected by grammar.
 *
 * @param lexer The lexer
 */
static uint32_t skip_leading_whitespace(TSLexer *lexer)
{
    uint32_t count = 0;
    while (lexer->lookahead == ' ' || lexer->lookahead == '\t') {
        lexer->advance(lexer, true);
        count++;
    }
    return count;
}

/**
 * @brief Check if text follows the line of a macro in a %description
 *
 * "%name is a tool" is text when other text follows it. When a section or the
 * end of the file follows, like after "%lang_package -n foo", the macro may
 * expand to sections, and it ends the description. The lines of other macros
 * don't tell, so the scan goes on after them.
 */
static bool text_follows(TSLexer *lexer)
{
    for (int lines = 0; lines < MAX_DESCRIPTION_LINES; lines++) {
        while (!lexer->eof(lexer) && lexer->lookahead != '\n') {
            advance(lexer);
        }
        while (is_space(lexer->lookahead)) {
            advance(lexer);
        }
        if (lexer->eof(lexer) || lexer->lookahead == '#') {
            return false;
        }
        if (lexer->lookahead != '%') {
            return true;
        }
        advance(lexer);
        if (lexer->lookahead == '{') {
            /* A macro alone on its line, or the start of a text or a path */
            while (!lexer->eof(lexer) && lexer->lookahead != '\n' &&
                   lexer->lookahead != '}') {
                advance(lexer);
            }
            if (lexer->lookahead != '}') {
                return false;
            }
            advance(lexer);
            if (!is_space(lexer->lookahead) && !lexer->eof(lexer)) {
                return true;
            }
            continue;
        }
        char keyword[64];
        size_t len = 0;
        while (is_identifier_char(lexer->lookahead)) {
            if (len < sizeof(keyword)) {
                keyword[len++] = (char)lexer->lookahead;
            }
            advance(lexer);
        }
        /* The macro may start a %files too: %doc is one of its files */
        if (is_keyword(keyword, len) || is_if_macro(keyword, len) ||
            is_files_keyword(keyword, len)) {
            return false;
        }
    }
    return false;
}

/**
 * @brief Check if a closing brace follows for the macro expansion around
 *
 * rpm reads the next lines until the braces are balanced, and a backslash
 * escapes the character after it.
 */
static bool macro_closes(TSLexer *lexer)
{
    uint32_t depth = 0;

    for (int lines = 0; lines < MAX_MACRO_LINES && !lexer->eof(lexer);) {
        if (lexer->lookahead == '\\') {
            lexer->advance(lexer, false);
        } else if (lexer->lookahead == '{') {
            depth++;
        } else if (lexer->lookahead == '}' && depth-- == 0) {
            return true;
        }
        if (lexer->lookahead == '\n') {
            lines++;
        }
        lexer->advance(lexer, false);
    }
    return false;
}

/**
 * @brief Scan a section at the start of one of the next lines
 *
 * Only blank lines can be before it.
 */
static bool scan_next_section(TSLexer *lexer)
{
    bool line_start = false;
    while (is_space(lexer->lookahead)) {
        line_start = lexer->lookahead == '\n';
        lexer->advance(lexer, true);
    }
    char keyword[64];
    size_t len = 0;
    if (!line_start || !consume_percent_and_identifier(lexer,
                                                       keyword,
                                                       sizeof(keyword),
                                                       &len,
                                                       true,
                                                       true,
                                                       0)) {
        return false;
    }
    const struct SectionKeyword *kw = lookup_section_keyword(keyword, len);
    if (kw == NULL || !ends_name(lexer)) {
        return false;
    }
    lexer->mark_end(lexer);
    lexer->result_symbol = kw->token;
    return true;
}

/**
 * @brief Main scanning function for RPM spec tokens
 *
 * This is the primary entry point for external token recognition. It handles
 * tokens that cannot be expressed in the grammar DSL alone, such as tokens
 * requiring keyword exclusion, context-aware lookahead, or balanced delimiter
 * tracking.
 *
 * Token categories (in priority order):
 *
 * 1. **Percent-prefixed tokens** (conditionals, parametric macros)
 *    Scanner consumes the '%' as part of the token:
 *    - Conditionals: `%if`, `%ifarch`, `%else`, `%endif`, etc.
 *    - Parametric macros: `%configure --prefix=/usr` (only at line start)
 *
 *    These require peeking at the keyword after '%' to route correctly.
 *    Conditionals have priority over parametric macros.
 *    MUST be checked first so section keywords are recognized during
 *    error recovery.
 *
 * 2. **Simple macro tokens** (SIMPLE_MACRO, NEGATED_MACRO, etc.)
 *    Grammar handles '%', scanner matches the identifier:
 *    - `%name` -> grammar matches '%', scanner matches 'name'
 *    - `%{name}` -> handled entirely by grammar
 *
 * 3. **Contextual tokens** (EXPAND_CODE, SCRIPT_CODE)
 *    Only valid inside specific constructs:
 *    - EXPAND_CODE: inside `%{expand:...}`
 *    - SCRIPT_CODE: inside `%(...)`
 *
 *    These are checked LAST because they are greedy and would consume
 *    section keywords during error recovery if checked earlier.
 *
 * @param scanner The scanner state (for lookahead caching)
 * @param lexer The tree-sitter lexer
 * @param valid_symbols Array indicating which tokens are valid at this position
 * @return true if a token was matched, false otherwise
 */
static inline bool
rpmspec_scan(struct Scanner *scanner, TSLexer *lexer, const bool *valid_symbols)
{
    /*
     * The section after an unfinished %(...), see scan_shell_content(). The
     * parser asks again for this line end after inserting the parenthesis.
     */
    bool shell_unclosed = scanner->shell_unclosed;
    scanner->shell_unclosed = false;
    if (shell_unclosed && !valid_symbols[ERROR_SENTINEL] &&
        (valid_symbols[SCRIPT_CODE] || valid_symbols[NEWLINE]) &&
        lexer->lookahead == '%') {
        lexer->mark_end(lexer);
        lexer->result_symbol = NEWLINE;
        return true;
    }

    /*
     * A macro right after the previous part of a dependency name, like
     * %{?_isa} in %{name}-libs%{?_isa}, continues it, where a blank would
     * start another dependency: checked before skipping the blanks.
     * Skipped during error recovery, where every token is valid.
     */
    if (valid_symbols[MACRO_JOIN] && lexer->lookahead == '%' &&
        !(valid_symbols[EXPAND_CODE] && valid_symbols[SCRIPT_CODE])) {
        lexer->mark_end(lexer);
        lexer->result_symbol = MACRO_JOIN;
        return true;
    }

    /*
     * In a URL, a # right after a macro goes on with it, like in
     * %{url}#/foo.tar.gz. After a blank or at the start of a line, it starts a
     * comment.
     */
    if (valid_symbols[URL_FRAGMENT] && !valid_symbols[ERROR_SENTINEL] &&
        lexer->lookahead == '#' && lexer->get_column(lexer) > 0) {
        return scan_hash(lexer, URL_FRAGMENT);
    }

    /*
     * The text after %else or %endif, up to the end of the line. A letter right
     * after the keyword makes another name, like %endifx.
     */
    if (valid_symbols[EXTRA_TEXT] && !valid_symbols[ERROR_SENTINEL] &&
        (skip_leading_whitespace(lexer) > 0 ||
         !is_identifier_start(lexer->lookahead)) &&
        !is_space(lexer->lookahead) && lexer->lookahead != '#' &&
        lexer->lookahead != '\\' && !lexer->eof(lexer)) {
        while (!lexer->eof(lexer) && lexer->lookahead != '\n') {
            bool blank = is_space(lexer->lookahead);
            lexer->advance(lexer, false);
            if (!blank) {
                lexer->mark_end(lexer);
            }
        }
        lexer->result_symbol = EXTRA_TEXT;
        return true;
    }

    /* The end of the line of %ifpython2 */
    if (valid_symbols[NO_CONDITION] && !valid_symbols[ERROR_SENTINEL] &&
        scanner->no_condition) {
        skip_leading_whitespace(lexer);
        if (is_space(lexer->lookahead) || lexer->lookahead == '#' ||
            lexer->eof(lexer)) {
            lexer->mark_end(lexer);
            scanner->no_condition = false;
            lexer->result_symbol = NO_CONDITION;
            return true;
        }
    }

    /*
     * 0. Handle newlines for line-sensitive contexts
     *
     * When the grammar expects a newline (valid_symbols[NEWLINE] is true),
     * we emit the NEWLINE token to give it priority over extras.
     *
     * When the grammar doesn't expect a newline, skip them as whitespace.
     * This ensures newlines are consumed as extras in contexts where they
     * don't matter (like between statements).
     *
     * IMPORTANT: Don't skip whitespace when content tokens (EXPAND_CODE,
     * SCRIPT_CODE) are valid - they need to capture whitespace as content.
     */
    /* Whether the scan skipped a line end, and the blanks skipped since */
    bool line_end_skipped = false;
    uint32_t blanks = 0;
    bool skipped_whitespace = false;
    bool percent_read = false;

    /* A macro after blanks, on the same line, and not during error recovery */
    if (valid_symbols[SAME_LINE] &&
        !(valid_symbols[EXPAND_CODE] && valid_symbols[SCRIPT_CODE])) {
        blanks = skip_leading_whitespace(lexer);
        if (lexer->lookahead == '%') {
            lexer->mark_end(lexer);
            lexer->result_symbol = SAME_LINE;
            return true;
        }
    }

    if (!valid_symbols[EXPAND_CODE] && !valid_symbols[SCRIPT_CODE]) {
        /*
         * Only skip blanks before the end of the file: the grammar ends the
         * line itself when there is a newline.
         */
        if (valid_symbols[END_OF_FILE]) {
            blanks = skip_leading_whitespace(lexer);
            if (lexer->eof(lexer)) {
                lexer->mark_end(lexer);
                lexer->result_symbol = END_OF_FILE;
                return true;
            }
        }

        /*
         * Inside a macro expansion like %{name}. This code does not run
         * during error recovery, where every token is valid, EXPAND_CODE
         * included.
         */
        bool in_macro = valid_symbols[MACRO_CLOSE];

        /*
         * The value of a tag must be on its line. When it is missing, the
         * parser reads this line end again after inserting the value.
         */
        bool no_value = valid_symbols[VALUE] || valid_symbols[EMPTY_LINE_END];
        enum TokenType line_end_token = no_value ? EMPTY_LINE_END : NEWLINE;

        /*
         * When no brace closes such an expansion, the scanner emits the line
         * end where the grammar does not expect it. The error then stays on
         * the line, instead of taking the next lines as arguments.
         */
        bool emit_newline = valid_symbols[NEWLINE] || in_macro || no_value ||
                            valid_symbols[VERSION_VALUE] ||
                            valid_symbols[NO_CONDITION];

        while (is_space(lexer->lookahead)) {
            if (lexer->lookahead == '\n') {
                if (emit_newline) {
                    /* Emit newline token */
                    lexer->advance(lexer, false);
                    lexer->mark_end(lexer);
                    lexer->result_symbol = in_macro && macro_closes(lexer)
                                               ? MACRO_LINE_END
                                               : line_end_token;
                    return true;
                }
                /* Skip newline as whitespace */
            } else if (lexer->lookahead == '\r') {
                if (emit_newline) {
                    /* Handle \r\n or just \r */
                    lexer->advance(lexer, false);
                    if (lexer->lookahead == '\n') {
                        lexer->advance(lexer, false);
                    }
                    lexer->mark_end(lexer);
                    lexer->result_symbol = in_macro && macro_closes(lexer)
                                               ? MACRO_LINE_END
                                               : line_end_token;
                    return true;
                }
                /* Skip carriage return as whitespace */
            }
            bool line_end =
                lexer->lookahead == '\n' || lexer->lookahead == '\r';
            line_end_skipped |= line_end;
            lexer->advance(lexer, true); /* skip */
            blanks = line_end ? 0 : blanks + 1;
            skipped_whitespace = true;
        }

        /* Inside a macro expansion, an escaped line end is like the others */
        if (in_macro && lexer->lookahead == '\\') {
            lexer->advance(lexer, false);
            if (lexer->lookahead == '\r') {
                lexer->advance(lexer, false);
            }
            if (lexer->lookahead != '\n') {
                return false;
            }
            lexer->advance(lexer, false);
            lexer->mark_end(lexer);
            lexer->result_symbol =
                macro_closes(lexer) ? MACRO_LINE_END : NEWLINE;
            return true;
        }

        if (in_macro && lexer->lookahead == '}') {
            lexer->advance(lexer, false);
            lexer->mark_end(lexer);
            lexer->result_symbol = MACRO_CLOSE;
            return true;
        }

        /*
         * rpm does not need a newline after the last line, so the end of the
         * file ends it with an empty token. The scanner emits it only once:
         * the grammar accepts any number of empty lines in a script.
         */
        if ((valid_symbols[NEWLINE] || no_value ||
             valid_symbols[VERSION_VALUE]) &&
            !scanner->last_line_ended && lexer->eof(lexer) &&
            lexer->get_column(lexer) > 0) {
            scanner->last_line_ended = true;
            lexer->mark_end(lexer);
            lexer->result_symbol = line_end_token;
            return true;
        }
    }

    /* A # that is text, where the lexer would read a comment */
    if (valid_symbols[HASH_WORD] && !valid_symbols[ERROR_SENTINEL] &&
        lexer->lookahead == '#') {
        return scan_hash(lexer, HASH_WORD);
    }

    /*
     * During error recovery, a section after a line end ends the error. The
     * lexer would only read its %, which may fit in the unfinished line.
     */
    if (valid_symbols[ERROR_SENTINEL] && is_space(lexer->lookahead)) {
        return scan_next_section(lexer);
    }

    /*
     * 1. Percent-prefixed tokens - scanner handles the '%'
     *
     * This handles:
     * - Conditionals (%if, %else, etc.)
     * - Parametric macros (%configure)
     * - Scriptlet sections (%prep, %build, %conf, etc.)
     *
     * Section tokens are checked here (not separately) to prevent %conf
     * from matching %configure. We consume %identifier once, then check
     * in order: conditionals, sections, parametric macros.
     */
    bool conditionals_valid = any_conditional_valid(valid_symbols);
    bool parametric_valid = valid_symbols[PARAMETRIC_MACRO_NAME];
    bool sections_valid = any_section_token_valid(valid_symbols);
    /*
     * rpm expands every line of a %description as it reads it, so a line
     * starting with %define, %global or %undefine defines a macro. A
     * zero-width marker before it ends the text there. Skipped during
     * error recovery, where every token is valid.
     */
    bool text_define_valid =
        valid_symbols[TEXT_MACRO_DEFINITION_START] &&
        !(valid_symbols[EXPAND_CODE] && valid_symbols[SCRIPT_CODE]);

    /* The code inside %{expand:...} and %(...) has no sections */
    bool percent_valid = valid_symbols[PERCENT] &&
                         !valid_symbols[EXPAND_CODE] &&
                         !valid_symbols[SCRIPT_CODE];

    if (conditionals_valid || parametric_valid || sections_valid ||
        text_define_valid || percent_valid) {
        /*
         * Determine if parametric macros should match in this context.
         *
         * In scriptlet context (inside %build, %install, etc.), we use shell
         * semantics: macros expand inline and the rest is shell arguments.
         *   %gobuild -o foo bar   <- %gobuild is simple, "-o foo bar" is shell
         *
         * Outside scriptlet context (top-level, inside %ifarch, etc.), we use
         * macro semantics: the macro consumes arguments.
         *   %bcond_without luajit <- %bcond_without is parametric with arg
         */
        bool allow_parametric = !in_scriptlet_context(valid_symbols);

        /* Skip any remaining whitespace */
        blanks += skip_leading_whitespace(lexer);

        if (lexer->lookahead == '%') {
            lexer->mark_end(lexer);
            percent_read = true;

            char keyword[64];
            size_t keyword_len = 0;

            if (consume_percent_and_identifier(lexer,
                                               keyword,
                                               sizeof(keyword),
                                               &keyword_len,
                                               !text_define_valid,
                                               line_end_skipped,
                                               blanks)) {
                bool text_define =
                    text_define_valid &&
                    (strequal("define", keyword, keyword_len) ||
                     strequal("global", keyword, keyword_len) ||
                     strequal("undefine", keyword, keyword_len)) &&
                    is_horizontal_space(lexer->lookahead);
                bool conditional =
                    conditionals_valid && is_cond_keyword(keyword, keyword_len);

                /*
                 * A line of a changelog entry that starts with blanks
                 * continues the entry, even with a macro. The sentinel is
                 * valid during error recovery too.
                 */
                bool changelog_text = valid_symbols[CHANGELOG_LINE] &&
                                      !valid_symbols[ERROR_SENTINEL] &&
                                      blanks > 0;

                /*
                 * rpm reads a conditional only at the start of a line, after
                 * blanks. Elsewhere, %if is text, like an unknown macro. The
                 * same goes for a macro definition inside text.
                 *
                 * After a call to get_column, tree-sitter parses the token
                 * again when an edit moves it on its line. The scanner thus
                 * calls it only for these keywords and for the macros with
                 * arguments in text, and only when it skipped no line end. The
                 * lexer is after the keyword here, so the column includes the %
                 * and the keyword.
                 */
                bool parametric = parametric_valid && allow_parametric &&
                                  is_horizontal_space(lexer->lookahead);
                bool line_start =
                    (text_define || conditional ||
                     (parametric && text_define_valid)) &&
                    (line_end_skipped ||
                     lexer->get_column(lexer) == blanks + 1 + keyword_len);

                /* Macro definition line inside text: zero-width marker */
                if (text_define && line_start) {
                    lexer->result_symbol = TEXT_MACRO_DEFINITION_START;
                    return true;
                }

                /* Try conditional (highest priority among keywords) */
                if (conditional && line_start) {
                    if (try_scan_conditional(scanner,
                                             lexer,
                                             valid_symbols,
                                             keyword,
                                             keyword_len)) {
                        return true;
                    }
                }

                /* rpm reads a section only at the start of a line, without
                 * blanks before it, and when a blank or a line end follows its
                 * name */
                if (valid_symbols[SECTION_TEXT] &&
                    !valid_symbols[ERROR_SENTINEL] &&
                    ((is_section_keyword(keyword, keyword_len) &&
                      (blanks > 0 || !ends_name(lexer) ||
                       (!line_end_skipped &&
                        lexer->get_column(lexer) > 1 + keyword_len))) ||
                     (strequal("undefine", keyword, keyword_len) &&
                      !line_end_skipped &&
                      lexer->get_column(lexer) > blanks + 1 + keyword_len))) {
                    lexer->mark_end(lexer);
                    lexer->result_symbol = SECTION_TEXT;
                    return true;
                }

                /* Try section token (with word boundary check) */
                if (sections_valid && !is_identifier_char(lexer->lookahead)) {
                    const struct SectionKeyword *kw =
                        lookup_section_keyword(keyword, keyword_len);
                    if (kw != NULL && valid_symbols[kw->token]) {
                        lexer->mark_end(lexer);
                        lexer->result_symbol = kw->token;
                        return true;
                    }
                }

                /*
                 * Try parametric macro. In a %description, it is a macro in
                 * the text, unless it is a line after the text.
                 */
                if (parametric_valid && !changelog_text &&
                    (!text_define_valid || line_start) &&
                    try_scan_parametric_macro(lexer,
                                              allow_parametric,
                                              keyword,
                                              keyword_len)) {
                    /* The tags after %package_start are not text */
                    if (!text_define_valid ||
                        strncmp(keyword, "package", 7) == 0 ||
                        !text_follows(lexer)) {
                        return true;
                    }
                    /* The lexer would read a section in %post_service */
                    lexer->result_symbol = SECTION_TEXT;
                    return valid_symbols[SECTION_TEXT] &&
                           starts_like_keyword(keyword, keyword_len);
                }

                /* A macro, not a section: the grammar reads its name next */
                if (percent_valid &&
                    starts_like_keyword(keyword, keyword_len)) {
                    /* The end of the token is before the % of these macros */
                    bool marker =
                        text_define_valid &&
                        (keyword[0] == 'd' || keyword[0] == 'g' ||
                         keyword[0] == 'u') &&
                        (line_end_skipped ||
                         lexer->get_column(lexer) == blanks + 1 + keyword_len);
                    lexer->result_symbol =
                        marker ? TEXT_MACRO_DEFINITION_START : PERCENT;
                    return true;
                }
            } else if (keyword_len == 0 && valid_symbols[LONE_PERCENT]) {
                return scan_lone_percent(lexer);
            }
        }
    }

    if (valid_symbols[LONE_QUOTE] && !valid_symbols[ERROR_SENTINEL] &&
        !percent_read && lexer->lookahead == '"') {
        return scan_lone_quote(lexer);
    }

    /* A literal %, unless the code above has read a % and a name already */
    if (valid_symbols[LONE_PERCENT] && !percent_read &&
        lexer->lookahead == '%') {
        lexer->advance(lexer, false);
        return scan_lone_percent(lexer);
    }

    /*
     * 2. Simple macro tokens - grammar handles '%', scanner matches identifier
     */
    bool macros_valid =
        valid_symbols[SIMPLE_MACRO] || valid_symbols[NEGATED_MACRO] ||
        valid_symbols[SPECIAL_MACRO] || valid_symbols[ESCAPED_PERCENT];

    /*
     * During error recovery, every token is valid. A word would then be the
     * name of a macro, even without its %, and the parser could not resume
     * at the next tag or section.
     */
    if (macros_valid && !valid_symbols[ERROR_SENTINEL]) {
        /*
         * The name of a macro follows its % right away. A lone % at the end
         * of a line must not take the % of the next line as %%.
         */
        return !skipped_whitespace && scan_macro(lexer, valid_symbols);
    }

    /*
     * 3. Contextual content tokens - only valid inside specific constructs
     *
     * These are checked LAST because they are greedy. They would consume
     * the rest of the file during error recovery, so they are not scanned
     * then.
     * - EXPAND_CODE: content inside %{expand:...}
     * - SCRIPT_CODE: content inside %(...)
     */
    if (valid_symbols[ERROR_SENTINEL]) {
        return false;
    }

    if (valid_symbols[EXPAND_CODE] && scan_expand_content(lexer)) {
        lexer->result_symbol = EXPAND_CODE;
        return true;
    }

    if (valid_symbols[SCRIPT_CODE] && scan_shell_content(scanner, lexer)) {
        lexer->result_symbol = SCRIPT_CODE;
        return true;
    }

    return false;
}

/* ========================================================================== */
/* TREE-SITTER API                                                            */
/* ========================================================================== */

/**
 * @brief Serializes the scanner state into a byte buffer
 *
 * This function copies the complete state of the scanner into the given byte
 * buffer and returns the number of bytes written. Used by Tree-sitter for
 * incremental parsing and error recovery.
 *
 * @param scanner The scanner instance to serialize
 * @param buffer The byte buffer to write the state to
 * @return The number of bytes written to the buffer
 */
static inline unsigned rpmspec_serialize(struct Scanner *scanner, char *buffer)
{
    /* Serialize the lookahead cache, and the end of the last line */
    if (5 > TREE_SITTER_SERIALIZATION_BUFFER_SIZE) {
        return 0;
    }

    buffer[0] = scanner->lookahead_cache_valid ? 1 : 0;
    buffer[1] = scanner->lookahead_has_section ? 1 : 0;
    buffer[2] = scanner->last_line_ended ? 1 : 0;
    buffer[3] = scanner->no_condition ? 1 : 0;
    buffer[4] = scanner->shell_unclosed ? 1 : 0;

    return 5;
}

/**
 * @brief Deserializes the scanner state from a byte buffer
 *
 * This function restores the state of the scanner based on the bytes that were
 * previously written by the serialize function. Used by Tree-sitter for
 * incremental parsing and error recovery.
 *
 * @param scanner The scanner instance to restore state to
 * @param buffer The byte buffer containing the serialized state
 * @param length The number of bytes to read from the buffer
 */
static inline void rpmspec_deserialize(struct Scanner *scanner,
                                       const char *buffer,
                                       unsigned length)
{
    /* Clear cache by default */
    scanner->lookahead_cache_valid = false;
    scanner->lookahead_has_section = false;
    scanner->last_line_ended = false;
    scanner->no_condition = false;
    scanner->shell_unclosed = false;

    if (length < 5) {
        return;
    }

    scanner->lookahead_cache_valid = buffer[0] != 0;
    scanner->lookahead_has_section = buffer[1] != 0;
    scanner->last_line_ended = buffer[2] != 0;
    scanner->no_condition = buffer[3] != 0;
    scanner->shell_unclosed = buffer[4] != 0;
}

/**
 * @brief Creates and initializes a new scanner instance
 *
 * This function is called by Tree-sitter to create a new external scanner
 * instance. It allocates memory and initializes the scanner state.
 *
 * @return A pointer to the newly created scanner instance
 */
void *tree_sitter_rpmspec_external_scanner_create(void)
{
    struct Scanner *scanner = ts_calloc(1, sizeof(struct Scanner));

    return scanner;
}

/**
 * @brief Destroys a scanner instance and frees its memory
 *
 * This function is called by Tree-sitter to clean up and destroy an external
 * scanner instance, releasing all allocated memory.
 *
 * @param payload The scanner instance to destroy (cast from void*)
 */
void tree_sitter_rpmspec_external_scanner_destroy(void *payload)
{
    struct Scanner *scanner = (struct Scanner *)payload;

    ts_free(scanner);
}

/**
 * @brief Tree-sitter API function for serializing scanner state
 *
 * This is the Tree-sitter external scanner API function that delegates
 * to the internal serialization implementation.
 *
 * @param payload The scanner instance (cast from void*)
 * @param buffer The buffer to write serialized state to
 * @return The number of bytes written
 */
unsigned tree_sitter_rpmspec_external_scanner_serialize(void *payload,
                                                        char *buffer)
{
    struct Scanner *scanner = (struct Scanner *)payload;

    return rpmspec_serialize(scanner, buffer);
}

/**
 * @brief Tree-sitter API function for deserializing scanner state
 *
 * This is the Tree-sitter external scanner API function that delegates
 * to the internal deserialization implementation.
 *
 * @param payload The scanner instance (cast from void*)
 * @param buffer The buffer containing serialized state
 * @param length The number of bytes to read from the buffer
 */
void tree_sitter_rpmspec_external_scanner_deserialize(void *payload,
                                                      const char *buffer,
                                                      unsigned length)
{
    struct Scanner *scanner = (struct Scanner *)payload;

    rpmspec_deserialize(scanner, buffer, length);
}

/**
 * @brief Tree-sitter API function for scanning tokens
 *
 * This is the main Tree-sitter external scanner API function that delegates
 * to the internal scanning implementation. Called by Tree-sitter during parsing
 * to recognize external tokens.
 *
 * @param payload The scanner instance (cast from void*)
 * @param lexer The Tree-sitter lexer instance
 * @param valid_symbols Array indicating which token types are valid at this
 * position
 * @return true if a token was successfully recognized, false otherwise
 */
bool tree_sitter_rpmspec_external_scanner_scan(void *payload,
                                               TSLexer *lexer,
                                               const bool *valid_symbols)
{
    struct Scanner *scanner = (struct Scanner *)payload;

    return rpmspec_scan(scanner, lexer, valid_symbols);
}
