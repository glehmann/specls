; Syntax highlighting queries for tree-sitter-rpmspec
;
; Organized following the structure of an RPM spec file:
; 1. Preamble (tags, dependencies)
; 2. Scriptlets (%prep, %build, %install, etc.)
; 3. Files section
; 4. Macros
; 5. Conditionals
; 6. Literals and operators

; =============================================================================
; PREAMBLE
; =============================================================================

; Tags like Name:, Version:, Release:, etc.
[
  (tag)
  (dependency_tag)
] @type.definition

; Dependency tag qualifier (e.g., post in Requires(post):)
(qualifier) @attribute.builtin

; Boolean dependency operators
[
  "if"
  "else"
  "unless"
  "with"
  "without"
] @keyword.operator

; Boolean dependency parentheses
(boolean_dependency
  "(" @punctuation.bracket
  ")" @punctuation.bracket)

; -----------------------------------------------------------------------------
; Dependency Types
; -----------------------------------------------------------------------------

; ELF dependencies: libc.so.6(GLIBC_2.2.5)(64bit)
(elf_dependency
  soname: (soname) @module
  symbol_version: (elf_symbol_version) @property
  arch: (elf_arch) @attribute)

; Path dependencies: /usr/bin/pkg-config
(path_dependency) @string.special.path

; Qualified dependencies: perl(Carp), pkgconfig(glib-2.0)
(qualified_dependency
  name: (_) @function
  qualifier: (dependency_qualifier
    content: (_) @variable.parameter))

; ISA qualifiers override - known architecture patterns
((dependency_qualifier
   content: (word) @attribute)
 (#match? @attribute "^(x86-64|x86-32|aarch64|arm|ppc-64|ppc-32|s390x)$"))

; Simple dependencies: make, cmake-filesystem >= 3
; Note: qualified_dependency also has name field
(qualified_dependency
  name: (_) @module)
(dependency
  (word) @module)
(version_dependency
  (word) @module)

; Source tag file paths
(preamble_tag
  value: (file) @string.special.path)

; Description and package sections
(description
  "%description" @type.definition)
(package
  "%package" @type.definition)

; Sourcelist section
(sourcelist
  "%sourcelist" @type.definition)
(sourcelist
  (file) @string.special.path)

; Patchlist section
(patchlist
  "%patchlist" @type.definition)
(patchlist
  (file) @string.special.path)

; =============================================================================
; SCRIPTLETS
; =============================================================================

; Build scriptlets (%prep, %build, %install, %check, %clean)
(prep_scriptlet
  (section_prep) @module.builtin)
(generate_buildrequires
  (section_generate_buildrequires) @module.builtin)
(conf_scriptlet
  (section_conf) @module.builtin)
(build_scriptlet
  (section_build) @module.builtin)
(install_scriptlet
  (section_install) @module.builtin)
(check_scriptlet
  (section_check) @module.builtin)
(clean_scriptlet
  (section_clean) @module.builtin)

; Runtime scriptlets (%pre, %post, %preun, %postun, etc.)
[
  "%pre"
  "%post"
  "%preun"
  "%postun"
  "%pretrans"
  "%posttrans"
  "%preuntrans"
  "%postuntrans"
  "%verify"
] @module.builtin

; Scriptlet interpreter (-p <program>)
(script_interpreter
  "-p" @variable.parameter)
(interpreter_program) @string.special.path

; Scriptlet augment options (-a, -p for append/prepend)
(scriptlet_augment_option) @variable.parameter

; Expansion options of the runtime scriptlets (-e, -q)
(scriptlet_expansion_option) @variable.parameter

; Trigger scriptlets
[
  "%triggerprein"
  "%triggerin"
  "%triggerun"
  "%triggerpostun"
] @module.builtin

; File trigger scriptlets
[
  "%filetriggerin"
  "%filetriggerun"
  "%filetriggerpostun"
  "%transfiletriggerin"
  "%transfiletriggerun"
  "%transfiletriggerpostun"
] @module.builtin

; -----------------------------------------------------------------------------
; Prep macros (%setup, %autosetup, %patch, %autopatch)
; -----------------------------------------------------------------------------

[
  (setup_macro "%" @punctuation.special)
  (autosetup_macro "%" @punctuation.special)
  (autopatch_macro "%" @punctuation.special)
  (patch_macro "%" @punctuation.special)
]

; All prep macros use macro_option for their options via argument: field
[
  (setup_macro argument: (macro_option) @variable.parameter)
  (autosetup_macro argument: (macro_option) @variable.parameter)
  (autopatch_macro argument: (macro_option) @variable.parameter)
  (patch_macro argument: (macro_option) @variable.parameter)
]

; Patch number arguments
[
  (autopatch_macro (macro_argument) @number)
  (patch_macro (macro_argument) @number)
]

; =============================================================================
; FILES SECTION
; =============================================================================

(files
  "%files" @type.definition)

; File directives
[
  "%artifact"
  "%attr"
  "%caps"
  "%config"
  "%defattr"
  "%dir"
  "%doc"
  "%docdir"
  "%exclude"
  "%ghost"
  "%license"
  "%missingok"
  "%readme"
] @keyword.type

; %config options: noreplace, missingok
(config_option) @variable.parameter

; The %verify of the files lists the attributes to check. Its pattern
; comes after the one of the %verify scriptlet, so that it wins.
(verify
  "%verify" @keyword.type)

(verify
  [
    "caps"
    "filedigest"
    "group"
    "link"
    "maj"
    "md5"
    "min"
    "mode"
    "mtime"
    "not"
    "owner"
    "rdev"
    "size"
    "symlink"
    "user"
  ] @variable.parameter)

; =============================================================================
; CHANGELOG
; =============================================================================

(changelog
  "%changelog" @type.definition)

(changelog_entry
  ["*" "-"] @markup.list)

(changelog_header
  date: (changelog_date) @constant)

(changelog_header
  author: (changelog_author) @label)

(changelog_header
  (email) @string.special.url)

(changelog_header
  version: (changelog_version) @number)

; =============================================================================
; MACROS
; =============================================================================

; -----------------------------------------------------------------------------
; Macro definitions
; -----------------------------------------------------------------------------

(macro_definition
  "%" @punctuation.special
  ["define" "global"] @keyword.directive.define
  name: (identifier) @keyword.macro)

(macro_undefinition
  "%" @punctuation.special
  (identifier) @keyword.macro)

; -----------------------------------------------------------------------------
; Simple macro expansion (%name, %!name, %*, etc.)
; -----------------------------------------------------------------------------

(macro_simple_expansion
  "%" @punctuation.special
  (simple_macro) @constant.macro)

(macro_simple_expansion
  "%" @punctuation.special
  (negated_macro) @constant.macro)

(macro_simple_expansion
  "%" @punctuation.special
  (special_macro) @constant.macro)

; Option references in parametric macro bodies: %-f, %-f*
(macro_simple_expansion
  "%" @punctuation.special
  (macro_option))

; -----------------------------------------------------------------------------
; Parametric macro expansion (%name [options] [arguments])
; -----------------------------------------------------------------------------

; Note: parametric_macro_name includes the '%' prefix and is aliased to simple_macro
(macro_parametric_expansion
  name: (identifier) @function.macro)

(macro_parametric_expansion
  option: (macro_option) @variable.parameter)

(macro_parametric_expansion
  argument: (word) @variable.parameter)

(macro_parametric_expansion
  argument: (integer) @number)

(macro_parametric_expansion
  argument: (quoted_string) @string)

; Macro options in parametric expansions
(macro_option) @variable.parameter

; -----------------------------------------------------------------------------
; Brace macro expansion (%{name}, %{name:arg}, etc.)
; -----------------------------------------------------------------------------

(macro_expansion
  "%{" @punctuation.special
  "}" @punctuation.special) @none

; The argument of %{lua:...} is code, which the injections highlight
((macro_expansion
  (builtin) @constant.builtin
  argument: (_) @variable.parameter)
  (#not-eq? @constant.builtin "lua:"))

(macro_expansion
  (identifier) @constant.macro)

(macro_expansion
  (identifier)
  argument: [
    (word) @variable.parameter
    (concatenation
      (word) @variable.parameter)
  ])

; Conditional expansion (%{?name}, %{!?name})
(conditional_expansion
  condition: (identifier) @constant.macro)

; -----------------------------------------------------------------------------
; General macro rules
; -----------------------------------------------------------------------------

(special_variable_name) @constant
(builtin) @constant.builtin

; The undefine of %undefine is a directive like define, not a builtin
; like the others. Its pattern comes after theirs, so that it wins.
(macro_undefinition
  (builtin) @keyword.directive.define)

; =============================================================================
; CONDITIONALS
; =============================================================================

; Conditional directives
[
  "%if"
  "%ifarch"
  "%ifnarch"
  "%ifos"
  "%ifnos"
  "%elif"
  "%elifarch"
  "%elifos"
  "%else"
  "%endif"
] @keyword.conditional

; Macro conditional operators
[
  "defined"
  "undefined"
] @keyword.operator

; %{with foo}, %{defined foo}
[
  (with_operator
    "%{" @punctuation.special
    (identifier) @constant.macro
    "}" @punctuation.special)
  (defined_operator
    "%{" @punctuation.special
    (identifier) @constant.macro
    "}" @punctuation.special)
]

; =============================================================================
; LITERALS AND OPERATORS
; =============================================================================

; Numbers
(integer) @number
(float) @number.float
(version) @number.float

; Strings
(quoted_string) @string

; URLs
(url) @string.special.url

; Comments
(comment) @comment

; Inline %{dnl ...} comments
((builtin) @comment
  (#eq? @comment "dnl"))

((macro_expansion
  "%{" @comment
  (builtin) @_dnl)
  (#eq? @_dnl "dnl"))

((macro_expansion
  (builtin) @_dnl
  _ @comment)
  (#eq? @_dnl "dnl"))

; Comparison and logical operators
[
  "!="
  "<"
  "<="
  "="
  "=="
  ">"
  ">="
  "and"
  "&&"
  "or"
  "||"
] @operator
