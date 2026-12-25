Name: test
Version: 1
Release: 1
Summary: A test
License: MIT

%description
A test.

%build
echo "%{name}" > out
CFLAGS="%{optflags}" \
%configure \
    --with-first=%{_libdir}/first \
    --with-second=%{_libdir}/second \
%if 1
    --with-third \
%endif
    --with-fourth

%post -p <lua>
os.remove("out")

%files

%define next(b:) %{?-p:0.}%{lua:
  local t = { base = { 23 } };
  local number = tonumber(rpm.expand("%{?-b*}%{ver}"));
  print(number + 1);
}%{?dist}
