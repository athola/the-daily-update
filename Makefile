# The Daily Update - Makefile
# ============================
# Rust TUI application for news, weather, and stock aggregation
# Uses Cargo workspace for modular compilation

.PHONY: help lint test test-unit test-integration test-verbose test-crate \
        test-phone build release clean check fmt fmt-check run all precommit ci install install-phone

# Default target
.DEFAULT_GOAL := help

# Colors for output (always emitted)
CYAN := \033[36m
GREEN := \033[32m
YELLOW := \033[33m
RESET := \033[0m

##@ General

help: ## Display this help message
	@awk 'BEGIN {FS = ":.*##"; printf "\n$(CYAN)Usage:$(RESET)\n  make $(GREEN)<target>$(RESET)\n"} \
		/^[a-zA-Z_-]+:.*?##/ { printf "  $(GREEN)%-20s$(RESET) %s\n", $$1, $$2 } \
		/^##@/ { printf "\n$(YELLOW)%s$(RESET)\n", substr($$0, 5) }' $(MAKEFILE_LIST)

##@ Development

fmt: ## Format code using rustfmt (all workspace members)
	cargo fmt --all

fmt-check: ## Check formatting without applying changes (for CI)
	cargo fmt --all -- --check

check: ## Run cargo check for fast compilation validation
	cargo check --workspace

lint: ## Run clippy for linting with all warnings as errors
	cargo clippy $(LOCKED) --workspace --all-targets --all-features -- -D warnings

run: ## Run the application
	cargo run --package daily-update

##@ Testing

test: test-unit test-integration ## Run all tests (unit and integration)

test-unit: ## Run unit tests only (all workspace members)
	cargo test $(LOCKED) --workspace --lib --bins

test-integration: ## Run integration tests only
	cargo test $(LOCKED) --workspace --test '*'

test-phone: ## Test the phone page and widget (needs Node.js 20 and Chrome or Chromium)
	node --test crates/daily-update/tests/phone/*.test.mjs

test-verbose: ## Run all tests with verbose output
	cargo test --workspace -- --nocapture

test-crate: ## Run tests for a specific crate (usage: make test-crate CRATE=data)
ifndef CRATE
	$(error CRATE is required. Usage: make test-crate CRATE=<crate-name>)
endif
	cargo test --package $(CRATE)

##@ Build

build: ## Build the project in debug mode
	cargo build $(LOCKED) --workspace

release: ## Build the project in release mode
	cargo build --workspace --release

install: ## Install the release binary via cargo
	cargo install --locked --path crates/daily-update

PHONE_UNITS := daily-update-phone.service daily-update-phone.timer daily-update-terminal.service
# What restarts when a new version is installed
PHONE_RUNNING := daily-update-phone.timer daily-update-terminal.service
# As in the service files, which do not see the PATH of a shell
PHONE_PATH := $(HOME)/.local/bin:/usr/local/bin:/usr/bin:/bin
# The first version that the page's buttons for keys work with
TTYD_VERSION := 1.7.7

install-phone: ## Install the app and keep its phone page and terminal running (Linux, systemd)
	@export PATH="$(PHONE_PATH)"; for tool in tmux ttyd systemctl; do \
		command -v $$tool >/dev/null || { echo "$$tool is needed in $(PHONE_PATH)" >&2; exit 1; }; \
	done; \
	version=$$(ttyd --version | sed 's/[^0-9]*\([0-9.]*\).*/\1/'); \
	printf '%s\n' $(TTYD_VERSION) "$$version" | sort -CV || \
		{ echo "ttyd $(TTYD_VERSION) or newer is needed, not $$version" >&2; exit 1; }
	$(MAKE) install
	install -Dm644 contrib/phone/tmux.conf $(HOME)/.config/daily-update/tmux.conf
	install -Dm644 -t $(HOME)/.config/systemd/user $(addprefix contrib/phone/,$(PHONE_UNITS))
	systemctl --user daemon-reload
	systemctl --user enable $(PHONE_RUNNING)
	systemctl --user restart $(PHONE_RUNNING)
	@sleep 1; systemctl --user is-active $(PHONE_RUNNING) || \
		{ echo "See: journalctl --user -u daily-update-terminal" >&2; exit 1; }

clean: ## Clean build artifacts
	cargo clean

##@ Quality Assurance

all: ## Run full quality pipeline (format, lint, test, build)
	$(MAKE) fmt
	$(MAKE) lint
	$(MAKE) test
	$(MAKE) build

# A forgotten change to Cargo.lock must fail here and not be made silently
ci: LOCKED = --locked
ci: fmt-check lint test test-phone build ## Full CI pipeline (non-mutating format check)
	@printf "$(GREEN)CI checks passed!$(RESET)\n"

precommit: fmt-check lint test ## Run the same checks as the pre-commit hooks
	@printf "$(GREEN)Pre-commit checks passed!$(RESET)\n"
