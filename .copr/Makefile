# The source package of COPR's "make srpm" method, from the spec and the
# tarballs of its release, which spectool downloads. COPR runs it as root, in
# a mock chroot with network, at the root of the repository.
spec ?= dist/specls.spec
outdir ?= .

srpm:
	dnf -y install rpm-build rpmdevtools
	spectool -g -C $(outdir) $(spec)
	rpmbuild -bs --define "_sourcedir $(outdir)" --define "_srcrpmdir $(outdir)" $(spec)
