use std::io::Write;

use clap::{Args, Parser};
use toml_edit::{DocumentMut, value};
use xshell::{Shell, cmd};

/// Utility commands
#[derive(Parser, Debug)]
#[command(author, version, about, long_about)]
#[command(name = "cargo xtask")]
#[command(bin_name = "cargo xtask")]
enum Command {
    /// Bump the version, then tag and push the release
    Release(Release),
}

#[derive(Args, Debug)]
struct Release {
    /// The new version number
    version: String,
}

fn main() -> anyhow::Result<()> {
    match Command::parse() {
        Command::Release(args) => release(&args),
    }
}

const SPEC: &str = "dist/specls.spec";

fn release(args: &Release) -> anyhow::Result<()> {
    let sh = Shell::new()?;
    let version = &args.version;

    // Work on the main branch rather than on a detached HEAD, so that the
    // commit moves the branch.
    cmd!(sh, "git checkout main").run()?;
    cmd!(sh, "git pull origin main").run()?;

    // update the workspace Cargo.toml
    let toml = std::fs::read_to_string("Cargo.toml")?;
    let mut doc = toml.parse::<DocumentMut>()?;
    doc["workspace"]["package"]["version"] = value(version);
    std::fs::File::create("Cargo.toml")?.write_all(doc.to_string().as_bytes())?;
    cmd!(sh, "cargo test").run()?;
    // update the spec of the packages of the distributions, with a changelog
    // entry of git's user
    let format = "+%a %b %d %Y";
    let date = cmd!(sh, "date {format}").env("LC_ALL", "C").read()?;
    let name = cmd!(sh, "git config user.name").read()?;
    let email = cmd!(sh, "git config user.email").read()?;
    let spec = std::fs::read_to_string(SPEC)?;
    std::fs::write(SPEC, bump_spec(&spec, version, &date, &format!("{name} <{email}>"))?)?;
    // update vscode extension’s package.json
    sh.change_dir("editor/vscode");
    cmd!(sh, "npm version --no-git-tag-version {version}").run()?;
    // commit, tag and push
    let message = format!("chore: {version}");
    cmd!(sh, "git commit -am {message}").run()?;
    cmd!(sh, "git tag -am {version} {version}").run()?;
    cmd!(sh, "git push origin main {version}").run()?;
    eprintln!(
        "Now wait for the release workflow to complete, then publish the release on \
        https://github.com/glehmann/specls/releases/tag/{version}"
    );
    Ok(())
}

/// `spec` at `version`, with its Release reset to 1, and a changelog entry
/// of `packager` on `date`.
fn bump_spec(spec: &str, version: &str, date: &str, packager: &str) -> anyhow::Result<String> {
    let mut lines = Vec::new();
    let mut changelog = false;
    for line in spec.lines() {
        let tag = |name: &str| {
            line.strip_prefix(name).map(|v| &line[..line.len() - v.trim_start().len()])
        };
        if let Some(prefix) = tag("Version:") {
            lines.push(format!("{prefix}{version}"));
        } else if let Some(prefix) = tag("Release:") {
            lines.push(format!("{prefix}1%{{?dist}}"));
        } else {
            lines.push(line.to_string());
        }
        if line == "%changelog" {
            lines.push(format!("* {date} {packager} - {version}-1\n- Update to {version}\n"));
            changelog = true;
        }
    }
    anyhow::ensure!(changelog, "{SPEC} has no %changelog");
    Ok(lines.join("\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spec_is_bumped_with_a_changelog_entry() {
        let spec = "Name: specls\nVersion:        0.4.1\nRelease:        3%{?dist}\n\
                    %changelog\n* Mon Dec 21 2026 A <a@b> - 0.4.1-3\n- Old\n";
        assert_eq!(
            bump_spec(spec, "0.5.0", "Tue Dec 22 2026", "B <b@c>").unwrap(),
            "Name: specls\nVersion:        0.5.0\nRelease:        1%{?dist}\n%changelog\n\
             * Tue Dec 22 2026 B <b@c> - 0.5.0-1\n- Update to 0.5.0\n\n\
             * Mon Dec 21 2026 A <a@b> - 0.4.1-3\n- Old\n"
        );
        assert!(bump_spec("Version: 1\n", "2", "d", "p").is_err());
    }
}
