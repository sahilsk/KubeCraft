# K9sCraft build helpers.
#   make            build a release binary
#   make run        build and start the app
#   make demo       start the app against the bundled fake cluster
#   make test       run the tests
#   make dmg        macOS: build dist/K9sCraft-<version>.dmg (drag-to-Applications installer)
#                   (add TARGET=x86_64-apple-darwin for an Intel build on Apple Silicon)
#   make deb        Linux: build a .deb package in dist/ (installs cargo-deb if needed)
#   make tarball    Linux: dist/K9sCraft-<version>-linux-<arch>.tar.gz
#   make clean      remove build output

APP_NAME  := K9sCraft
BIN       := k9scraft
VERSION   := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
DIST      := dist
APP_DIR   := $(DIST)/$(APP_NAME).app
ICONSET   := $(DIST)/$(APP_NAME).iconset
ICNS      := $(DIST)/$(APP_NAME).icns
DMG       := $(DIST)/$(APP_NAME)-$(VERSION).dmg
DMG_STAGE := $(DIST)/dmg
# Optional cross-compile target, e.g. make dmg TARGET=x86_64-apple-darwin
TARGET    ?=
BIN_PATH  := $(if $(TARGET),target/$(TARGET)/release,target/release)/$(BIN)

.PHONY: all release build run demo test icns app dmg deb tarball clean

all: release

release:
	cargo build --release $(if $(TARGET),--target $(TARGET))

build:
	cargo build

run: release
	./target/release/$(BIN)

demo: release
	@mkdir -p $(DIST)
	@python3 tools/mock_apiserver.py & echo $$! > $(DIST)/mock.pid; sleep 1; \
	./target/release/$(BIN) --kubeconfig tools/demo-kubeconfig.yaml; \
	kill `cat $(DIST)/mock.pid` 2>/dev/null; rm -f $(DIST)/mock.pid

test:
	cargo test --release

# ---------- macOS packaging ----------

$(ICNS): assets/logo.png
	@mkdir -p $(ICONSET)
	@for s in 16 32 128 256 512; do \
		sips -z $$s $$s assets/logo.png --out $(ICONSET)/icon_$${s}x$${s}.png >/dev/null; \
		d=$$((s * 2)); sips -z $$d $$d assets/logo.png --out $(ICONSET)/icon_$${s}x$${s}@2x.png >/dev/null; \
	done
	iconutil -c icns $(ICONSET) -o $(ICNS)
	@rm -rf "$(ICONSET)"

icns: $(ICNS)

app: release $(ICNS)
	@rm -rf "$(APP_DIR)"
	@mkdir -p $(APP_DIR)/Contents/MacOS $(APP_DIR)/Contents/Resources
	cp $(BIN_PATH) $(APP_DIR)/Contents/MacOS/$(BIN)
	cp $(ICNS) $(APP_DIR)/Contents/Resources/$(APP_NAME).icns
	sed 's/@VERSION@/$(VERSION)/g' packaging/macos/Info.plist > $(APP_DIR)/Contents/Info.plist
	@printf 'APPL????' > $(APP_DIR)/Contents/PkgInfo
	@# Ad-hoc signature so the app opens without a developer account.
	codesign --force --deep --sign - $(APP_DIR)
	@echo "Built $(APP_DIR)"

dmg: app
	@rm -rf "$(DMG_STAGE)" "$(DMG)"
	@mkdir -p $(DMG_STAGE)
	cp -R $(APP_DIR) $(DMG_STAGE)/
	ln -s /Applications $(DMG_STAGE)/Applications
	hdiutil create -volname "$(APP_NAME) $(VERSION)" -srcfolder $(DMG_STAGE) -ov -fs HFS+ -format UDZO $(DMG)
	@rm -rf "$(DMG_STAGE)"
	@echo "Built $(DMG)"

# ---------- Linux packaging ----------

deb: release
	@command -v cargo-deb >/dev/null || cargo install cargo-deb --locked
	@mkdir -p $(DIST)
	cargo deb --no-build --output $(DIST)/

tarball: release
	@mkdir -p $(DIST)/$(APP_NAME)-$(VERSION)
	cp $(BIN_PATH) README.md LICENSE packaging/linux/k9scraft.desktop $(DIST)/$(APP_NAME)-$(VERSION)/
	cp assets/logo-256.png $(DIST)/$(APP_NAME)-$(VERSION)/k9scraft.png
	tar -czf $(DIST)/$(APP_NAME)-$(VERSION)-linux-$(shell uname -m).tar.gz -C $(DIST) $(APP_NAME)-$(VERSION)
	@rm -rf "$(DIST)/$(APP_NAME)-$(VERSION)"
	@echo "Built $(DIST)/$(APP_NAME)-$(VERSION)-linux-$(shell uname -m).tar.gz"

clean:
	cargo clean
	rm -rf "$(DIST)"
