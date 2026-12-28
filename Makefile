.PHONY: all frontend desktop tui fuse check test install uninstall
CARGO_TARGET_DIR ?= target
export CARGO_TARGET_DIR

all: desktop tui fuse

frontend:
	npm --prefix frontend ci --no-audit --no-fund
	npm --prefix frontend run build

desktop: frontend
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

install:
	./packaging/install.sh

uninstall:
	./packaging/uninstall.sh
