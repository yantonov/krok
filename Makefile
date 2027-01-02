.PHONY: build check clean coverage fmt fmt-check help help-all install integration-test lint outdated outdated-all release test

.DEFAULT_GOAL := help

help:
	@echo "Usage: make [target]"
	@echo ""
	@echo "  build    - Compile (debug)"
	@echo "  check    - Full verification"
	@echo "  install  - Build and install to ~/.local/bin"
	@echo ""
	@echo "Run 'make help-all' for the full list, including internal targets."

help-all:
	@echo "Public targets:"
	@echo "  build    - Compile (debug)"
	@echo "  check    - Full verification"
	@echo "  install  - Build and install to ~/.local/bin"
	@echo "  release  - Optimized release build"
	@echo "  test     - Run unit + integration tests"
	@echo ""
	@echo "Internal targets (typically called via check):"
	@echo "  clean            - Remove build artifacts"
	@echo "  coverage         - Coverage report (requires cargo-llvm-cov)"
	@echo "  fmt              - Auto-format"
	@echo "  fmt-check        - Check formatting (CI)"
	@echo "  integration-test - Run only integration tests"
	@echo "  lint             - Run clippy (-D warnings)"
	@echo "  outdated         - List outdated direct dependencies (requires cargo-outdated)"
	@echo "  outdated-all     - List outdated dependencies, including transitive (requires cargo-outdated)"

build:
	cargo build

test:
	cargo test

lint:
	cargo clippy -- -D warnings

fmt:
	cargo fmt

fmt-check:
	cargo fmt -- --check

check: lint fmt-check test
	@echo "ALL CHECKS PASSED"

clean:
	cargo clean

release:
	cargo build --release

install:
	bin/install/install-from-source.sh

integration-test:
	cargo test --test cli

coverage:
	cargo llvm-cov

outdated:
	cargo outdated -R

outdated-all:
	cargo outdated
