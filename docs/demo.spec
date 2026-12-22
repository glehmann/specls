%bcond static 0

Name:           lz4
Version:        1.10.0
Release:        1%{?dist}
Summary:        Extremely fast compression algorithm
License:        GPL-2.0-or-later AND BSD-2-Clause
URL:            https://lz4.org
Source0:        https://github.com/lz4/lz4/archive/v%{version}/%{name}-%{version}.tar.gz

BuildRequires:  gcc
BuildRequires:  make
BuildRequires:  gcc

%description
LZ4 is a lossless compression algorithm, with a compression speed above
500 MB/s per core, and a decoder of multiple GB/s per core.

%if %{with static}
%package        static
Summary:        Static library of %{name}
%description    static
The static library of LZ4.
%endif

%prep
%autosetup -p1

%build
%make_build PREFIX=%{_prefix} LIBDIR=%{_libdri}

%install
%make_install PREFIX=%{_prefix} LIBDIR=%{_libdir}
docdir=%{buildroot}%{_pkgdocdir}
install -Dpm 0644 NEWS -t "$docsdir"

%check
make check

%files
%license LICENSE
%{_bindir}/lz4
%{_mandir}/man1/lz4.1*
%{_libdir}/liblz4.so.1*

%if %{with static}
%files static
%{_libdir}/liblz4.a
%endif

%changelog
* Mon Dec 21 2026 Jane Packager <jane@example.com> - 1.10.0-1
- Update to 1.10.0
