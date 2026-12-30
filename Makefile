.PHONY: all frontend desktop tui fuse check test check-sync check-connect check-mount check-kio check-background check-notifications check-resume check-version check-release install uninstall
CARGO_TARGET_DIR ?= target
export CARGO_TARGET_DIR

all: desktop tui fuse

frontend:
	npm --prefix frontend ci --no-audit --no-fund
	npm --prefix frontend run build

desktop: frontend tui
	cargo build --locked --release -p pinedock-desktop
	install -Dm755 "$(CARGO_TARGET_DIR)/release/pinedock-desktop" bin/pinedock-desktop

tui:
	cargo build --locked --release -p pinedock-tui
	install -Dm755 "$(CARGO_TARGET_DIR)/release/pinedock-tui" bin/pinedock-tui

fuse:
	./fuse/build.sh

check:
	./pinedock-linux --doctor

test:
	cargo test --locked -p sproto -p pinedock-core -p pinedock-tui

check-sync:
	cargo test --locked -p sproto --lib delta::tests::rdiff_interop -- --ignored --nocapture
	python3 scripts/check-sync.py

check-version:
	python3 scripts/check-version.py

check-release:
	python3 scripts/check-version.py --release

check-resume:
	python3 scripts/check-resume.py

check-background:
	GDK_BACKEND=x11 LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a dbus-run-session -- /usr/bin/python3 scripts/check-background.py

check-notifications:
	python3 scripts/check-notifications.py

check-connect:
	python3 scripts/check-connect.py
	python3 scripts/check-terminal.py

check-mount:
	python3 scripts/check-connect.py --mount
	python3 scripts/check-mount.py
	python3 scripts/check-lazy.py
	python3 scripts/check-editors.py

check-kio:
	cmake -S scripts/kio -B "$(CARGO_TARGET_DIR)/kio"
	cmake --build "$(CARGO_TARGET_DIR)/kio"
	PINEDOCK_KIO_TEST="$(abspath $(CARGO_TARGET_DIR))/kio/kio-recycle" python3 scripts/check-lazy.py

install:
	./packaging/install.sh

uninstall:
	./packaging/uninstall.sh
