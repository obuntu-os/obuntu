.PHONY: all quickshell repo iso test clean

all: quickshell repo iso test

quickshell:
	./scripts/build-quickshell-deb.sh

repo:
	./scripts/build-apt-repo.sh

iso: repo
	./scripts/build-iso.sh

test:
	./tests/test-installer.sh
	./tests/verify-packages.sh
	./tests/verify-iso.sh

clean:
	rm -rf build/stage build/apt-repo dist/*.iso dist/*.sha256
