.PHONY: all quickshell repo iso windows test clean feature-status feature-status-check

all: quickshell repo iso test

quickshell:
	./scripts/build-quickshell-deb.sh

repo:
	./scripts/build-apt-repo.sh

iso: repo
	./scripts/build-iso.sh

windows:
	./scripts/build-obuntu-windows.sh

test:
	./tests/test-installer.sh
	./tests/test-launch-terminal.sh
	./tests/test-connect-remote.sh
	./tests/test-security-backports.sh
	./tests/test-needrestart-scans.sh
	./tests/verify-packages.sh
	./tests/verify-iso.sh

# Refresh README/docs/site feature-status blocks and badges from docs/feature-status.json
feature-status:
	python3 scripts/gen-feature-status.py

feature-status-check:
	python3 scripts/gen-feature-status.py --check

clean:
	rm -rf build/stage build/apt-repo dist/*.iso dist/*.sha256
