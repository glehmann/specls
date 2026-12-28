Name:           specls
Version:        0.9.0
Release:        1%{?dist}
Summary:        Language server for RPM spec files
# specls and its grammar are MIT. The crates it builds with add the others.
License:        MIT AND Unicode-3.0 AND (Apache-2.0 OR MIT) AND (MIT OR Unlicense)
URL:            https://github.com/glehmann/specls
Source0:        %{url}/archive/%{version}/%{name}-%{version}.tar.gz
# The crates specls builds with, from cargo vendor, attached to each release.
Source1:        %{url}/releases/download/%{version}/%{name}-%{version}-vendor.tar.xz

# rustc links the C objects of tree-sitter and of the grammar without the
# LTO plugin of GCC, so they must hold machine code rather than LTO bytecode.
%global _lto_cflags %{nil}

BuildRequires:  cargo >= 1.85
BuildRequires:  gcc
BuildRequires:  rust >= 1.85
Requires:       rpm
Recommends:     rpmlint

%description
specls is a language server for RPM spec files. It checks them as you type,
and can also run rpmlint, rpmcrab and ShellCheck. It gives the editors
completion, hover, go to definition, rename, code actions, folding and
semantic highlighting, with the macros of rpm.

%prep
%autosetup -a1
# Both licenses would install as LICENSE.
cp -p grammar/LICENSE LICENSE.grammar
mkdir -p .cargo
cat >.cargo/config.toml <<'EOF'
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
EOF

%build
%set_build_flags
# The flags of Fedora for Rust, or else the debug information for the
# debuginfo package.
export RUSTFLAGS="%{?build_rustflags}%{!?build_rustflags:-C debuginfo=2 -C strip=none}"
cargo build --release --frozen

%install
install -Dpm 0755 target/release/specls %{buildroot}%{_bindir}/specls

%check
cargo test --release --frozen

%files
%license LICENSE LICENSE.grammar
%doc README.md
%{_bindir}/specls

%changelog
* Mon Dec 28 2026 Gaëtan Lehmann <gaetan.lehmann@gmail.com> - 0.9.0-1
- Update to 0.9.0

* Fri Dec 25 2026 Gaëtan Lehmann <gaetan.lehmann@gmail.com> - 0.8.1-1
- Update to 0.8.1

* Fri Dec 25 2026 Gaëtan Lehmann <gaetan.lehmann@gmail.com> - 0.8.0-1
- Update to 0.8.0

* Wed Dec 23 2026 Gaëtan Lehmann <gaetan.lehmann@gmail.com> - 0.7.0-1
- Update to 0.7.0

* Tue Dec 22 2026 Gaëtan Lehmann <gaetan.lehmann@gmail.com> - 0.6.0-1
- Update to 0.6.0

* Mon Dec 21 2026 Gaëtan Lehmann <gaetan.lehmann@gmail.com> - 0.5.1-1
- Update to 0.5.1

* Mon Dec 21 2026 Gaëtan Lehmann <gaetan.lehmann@gmail.com> - 0.5.0-1
- Update to 0.5.0

* Mon Dec 21 2026 Gaëtan Lehmann <gaetan.lehmann@gmail.com> - 0.4.1-1
- Package specls
