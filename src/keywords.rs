//! Built-in help for keywords that rpm's spec manual skips or only lists.

/// The help for `word`, like `%global`, as Markdown.
pub fn describe(word: &str) -> Option<String> {
    let text = match word {
        "%global" => {
            "Defines a macro globally. rpm expands the body when it reads the definition.\n\n\
             ```spec\n%global branch stable\n%global archive foo-%{branch}.tar.gz\n```\n\n\
             `%{archive}` stays `foo-stable.tar.gz` even if you redefine `branch` later. \
             Use `%define` to look up `branch` each time you use `%{archive}`."
        }
        "%define" => {
            "Defines a macro whose body rpm expands each time you use it.\n\n\
             ```spec\n%define archive foo-%{branch}.tar.gz\n%global branch stable\n```\n\n\
             `%{archive}` expands to `foo-stable.tar.gz` even though `branch` is defined later. \
             With `%global`, rpm expands the body at definition time.\n\n\
             Inside a parametric macro, `%define` makes the definition local to that invocation."
        }
        "%undefine" => {
            "Removes the most recent definition of a macro. If there's an earlier definition, \
             rpm uses it again.\n\n\
             ```spec\n%global branch stable\n%global branch testing\n%undefine branch\n```\n\n\
             `%{branch}` now expands to `stable`."
        }
        "%autosetup" => {
            "Unpacks `Source0`, enters the source directory and applies all patches declared \
             in the spec.\n\n\
             ```spec\n%autosetup -n %{name}-v%{version} -p1\n```\n\n\
             - `-n DIR` enters `DIR` instead of `%{name}-%{version}`.\n\
             - `-p1` strips the first path component in each patch, such as `a/` or `b/`.\n\
             - `-S git` creates a Git repository and commits each patch separately.\n\
             - `-N` skips patching so you can apply patches later with `%autopatch`."
        }
        "%autopatch" => {
            "Applies patches after `%autosetup -N` or `%setup`. By default, rpm applies all \
             patches in the order they appear in the spec.\n\n\
             ```spec\n%autopatch -p1 -m 100 -M 199\n```\n\n\
             `-m 100 -M 199` selects patch numbers 100 through 199, inclusive. `-p1` strips \
             the first path component, so `a/src/foo.c` becomes `src/foo.c`.\n\n\
             To apply individual patches, list their numbers, as in `%autopatch 1 4 6`."
        }
        "%files" => {
            "Lists the files to include in a binary package. Use installed paths without \
             `%{buildroot}`. rpm builds a binary package only if it has a `%files` section.\n\n\
             ```spec\n%files devel\n%license COPYING\n%{_includedir}/foo/\n%{_libdir}/libfoo.so\n```\n\n\
             `%files devel` lists files for the `-devel` subpackage. A directory includes all \
             its contents. Use `%dir` to package just the directory.\n\n\
             Use `-f FILE` to read additional paths from a list such as the one `%find_lang` generates."
        }
        "%exclude" => {
            "Omits files that a directory or wildcard in `%files` would otherwise include.\n\n\
             ```spec\n%{_libdir}/foo/\n%exclude %{_libdir}/foo/*.a\n```\n\n\
             This leaves the static libraries in the buildroot. You can list them in another \
             subpackage or remove them during `%install` if no package needs them."
        }
        "%lang" => {
            "Marks a file with its language. rpm skips the file if the system's \
             `%_install_langs` setting excludes that language.\n\n\
             ```spec\n%lang(fr) %{_datadir}/locale/fr/LC_MESSAGES/foo.mo\n```\n\n\
             To tag translations automatically, run `%find_lang foo` in `%install` and load \
             the resulting list with `%files -f foo.lang`."
        }
        "%docdir" => {
            "Marks packaged files under a directory as documentation. `%docdir` alone \
             doesn't add any files to the package.\n\n\
             ```spec\n%docdir %{_datadir}/foo/help\n%{_datadir}/foo\n```\n\n\
             The second line includes the whole `foo` directory. Only files under `help` \
             get the documentation flag from `%docdir`."
        }
        "%changelog" => {
            "Records package changes, newest first. Start each entry with `*`, the date, \
             the maintainer's name and email, and the version and release.\n\n\
             ```spec\n* Mon Jan 05 2026 Jane Doe <jane@example.com> - 1.2-3\n- Fix the build\n```\n\n\
             rpm expands macros here too. Write `%%{version}` to show the literal text `%{version}`."
        }
        _ => return scriptlet(word),
    };
    Some(format!("**{word}**\n\n{text}"))
}

/// Help for runtime scriptlets and triggers.
fn scriptlet(word: &str) -> Option<String> {
    let script = |when: &str, (count, example): (&str, &str)| {
        format!(
            "{when}\n\n{count}\n\n\
             ```spec\n{word}\n{example}\n```\n\n\
             rpm uses `/bin/sh` by default. Use `-p` to choose another interpreter."
        )
    };
    let trigger = |when: &str| {
        format!(
            "{when}\n\n```spec\n{word} -- glibc < 2.40\n```\n\n\
             The condition after `--` matches versions of `glibc` older than 2.40. \
             `$1` counts installed instances of this package after the operation. \
             `$2` counts those of `glibc`."
        )
    };
    const PATHS: &str = "rpm passes matching paths on standard input, one per line.";
    let file_trigger = |when: &str, details: &str| {
        format!(
            "{when}\n\n```spec\n{word} -- /usr/share/icons/hicolor\n```\n\n\
             The path after `--` matches the directory and its contents. {details}"
        )
    };
    let install = (
        "`$1` counts installed instances of the package after installation. It's `1` on the first \
         install and usually `2` on upgrade, since rpm installs the new version before removing the old one.",
        "if [ \"$1\" -eq 1 ]; then\n  echo \"first installation\"\nfi",
    );
    let remove = (
        "`$1` counts instances of the package left after removal. It's `0` on final removal and \
         usually `1` on upgrade, since the new version is already installed.",
        "if [ \"$1\" -eq 0 ]; then\n  echo \"final removal\"\nfi",
    );
    let package_file_trigger =
        |when: &str| file_trigger(when, &format!("{PATHS} Higher `-P` priorities run first."));
    let text = match word {
        "%pre" => script(
            "Runs just before rpm installs the package's files. A nonzero exit stops installation \
             of this package.",
            install,
        ),
        "%post" => script("Runs just after rpm installs the package's files.", install),
        "%preun" => script(
            "Runs just before rpm removes the package's files. A nonzero exit stops removal \
             of this package.",
            remove,
        ),
        "%postun" => script("Runs just after rpm removes the package's files.", remove),
        "%pretrans" => "Runs at the start of the transaction that installs this package, before \
            any files change. A nonzero exit stops installation of this package.\n\n\
            On an empty system, even `/bin/sh` is missing. Use `%pretrans -p <lua>` to run \
            the script with rpm's built-in Lua interpreter."
            .into(),
        "%posttrans" => "Runs at the end of the transaction that installs this package. On \
            upgrade, the new version's `%posttrans` runs after the old version's `%postun`."
            .into(),
        "%preuntrans" => "Runs at the start of the transaction that removes this package. On \
            upgrade, the old version's `%preuntrans` runs before rpm installs the new version's files."
            .into(),
        "%postuntrans" => "Runs at the end of the transaction that removes this package. On \
            upgrade, the old version's `%postuntrans` runs after the new version's `%posttrans`."
            .into(),
        "%verifyscript" => "Runs when `rpm --verify` checks the package. Use `rpm --verify \
            --noscripts` to skip this check."
            .into(),
        "%triggerprein" => trigger(
            "Runs before rpm installs a matching package. It also runs before rpm installs \
             this package if a matching package is already installed.",
        ),
        "%triggerin" => trigger(
            "Runs after rpm installs a matching package. It also runs after rpm installs \
             this package if a matching package is already installed.",
        ),
        "%trigger" => trigger(
            "Short for `%triggerin`: runs after rpm installs a matching package. It also runs after \
             rpm installs this package if a matching package is already installed.",
        ),
        "%triggerun" => trigger(
            "Runs before rpm removes a matching package. It also runs before rpm removes \
             this package if a matching package is installed.",
        ),
        "%triggerpostun" => trigger("Runs after rpm removes a matching package."),
        "%filetriggerin" => package_file_trigger(
            "Runs once after rpm installs each package with matching files. It also runs when \
             rpm installs this package if matching files are already installed.",
        ),
        "%filetriggerun" => package_file_trigger(
            "Runs once before rpm removes each package with matching files. It also runs before \
             rpm removes this package if matching files are installed.",
        ),
        "%filetriggerpostun" => package_file_trigger(
            "Runs once after rpm removes each package with matching files.",
        ),
        "%transfiletriggerin" => file_trigger(
            "Runs once at the end of a transaction that installs matching files, even if \
             several packages install them.",
            PATHS,
        ),
        "%transfiletriggerun" => file_trigger(
            "Runs once at the start of a transaction that will remove matching files.",
            PATHS,
        ),
        "%transfiletriggerpostun" => file_trigger(
            "Runs once at the end of a transaction that removed matching files.",
            "Unlike `%transfiletriggerun`, this trigger gets no list of paths on standard input.",
        ),
        _ => return None,
    };
    Some(format!("**{word}**\n\n{text}"))
}
