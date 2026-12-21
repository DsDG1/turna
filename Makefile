# Turna build automation.
# Run `make help` to list targets.

.PHONY: help setup gen format-check format-check-python analyze test test-python test-python-coverage test-openwiki lint-python lint-gui lint-gui-rs guard-gui test-gui test-gui-rs typecheck-python dead-code unused-deps version-drift bundle-size n-plus-one agents-md-check docs-lint quality build-gui-rs docs-install docs-serve docs-build build-release build-release-smoke build-ohos ci clean

# Pick the available Python executable instead of encoding one spelling.
PYTHON ?= $(shell if command -v python3 >/dev/null 2>&1; then echo python3; else echo python; fi)

help: ## Show this help
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | \
		awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-20s\033[0m %s\n", $$1, $$2}'

setup: ## Install fresh-clone dependencies for Flutter, Python, and Rust
	flutter pub get
	$(PYTHON) -m pip install -r requirements-tools.txt -r requirements-dev.txt
	$(PYTHON) -m pip install -e "tool/gui[dev,ocr]"
	cargo fetch --manifest-path tool/gui_rs/Cargo.toml

gen: ## Run build_runner with the OHOS fork SDK when ohos/local.properties is present
	$(PYTHON) tool/run_codegen.py

analyze: ## Static analysis
	flutter analyze

format-check: ## Fail if any Dart file is not dart-format clean
	dart format --output=none --set-exit-if-changed lib test

format-check-python: ## Fail if root tool Python is not ruff-format clean
	$(PYTHON) -m ruff format --check tool/*.py

test: ## Run Dart tests
	flutter test

test-python: ## Run Python tool tests (with per-module timeout)
	$(PYTHON) tool/run_python_tests.py --timeout 15

test-python-coverage: ## Run root Python tests and enforce the coverage floor
	$(PYTHON) -m coverage run --source=tool --omit="tool/gui/*" -m unittest discover -s test -p "*_test.py"
	$(PYTHON) -m coverage report --fail-under=55

test-openwiki: ## Run OpenWiki docs unit tests
	$(PYTHON) -m unittest discover -s openwiki/tests -p "test_*.py"

lint-python: ## Lint root tool scripts with ruff
	$(PYTHON) -m ruff check tool/*.py

typecheck-python: ## Strict type-check for repository automation scripts
	$(PYTHON) -m mypy tool/check_*.py

dead-code: ## Detect unused Python code with vulture
	$(PYTHON) -m vulture tool --exclude tool/gui,tool/var,tool/workbuddy --min-confidence 80

unused-deps: ## Detect unused/missing Python dependencies with deptry
	$(PYTHON) -m deptry .
	cd tool/gui && $(PYTHON) -m deptry .

version-drift: ## Detect dependency and toolchain version drift
	$(PYTHON) tool/check_version_drift.py

bundle-size: ## Enforce bundle and binary size budgets
	$(PYTHON) tool/check_bundle_sizes.py

n-plus-one: ## Scan for N+1 database query loops
	$(PYTHON) tool/check_n_plus_one.py

agents-md-check: ## Validate AGENTS.md size, commands, and links
	$(PYTHON) tool/check_agents_md.py

docs-lint: ## Lint Markdown documentation with markdownlint-cli2
	npx --yes markdownlint-cli2@0.25.0 --config .markdownlint-cli2.jsonc

quality: agents-md-check format-check-python lint-python lint-gui typecheck-python test-openwiki version-drift bundle-size n-plus-one unused-deps dead-code docs-lint ## Run repo-wide quality gates

lint-gui: ## Lint the GUI editor with ruff (src and tests)
	$(PYTHON) -m ruff check --config tool/gui/pyproject.toml tool/gui

guard-gui: ## Enforce tool/gui layering + ratchet contract
	$(PYTHON) tool/gui/tool/check_ai_boundaries.py \
		--fail-private --fail-dialogs-app --fail-backend-app \
		--fail-backend-ui --fail-backend-qt --fail-dialogs-pipeline \
		--fail-undeclared-host-access \
		--fail-course-cli-binding
	# Numeric ratchet baselines live in tool/gui/tool/guard_limits.json
	# (single source; CLI flags override for one-off experiments only).
	# --fail-app-dialogs is deliberately NOT enabled: the contract treats
	# application -> dialogs as known debt (13 edges, composition-root only).
	# Its ceiling is enforced via max_app_dialogs_imports instead.
	$(PYTHON) tool/gui/tool/gen_module_tree.py --check

test-gui: ## Run GUI editor tests (full tier, one subprocess per module)
	cd tool/gui && $(PYTHON) run_gui_tests.py full -j 4

lint-gui-rs: ## Run Clippy lint gate on Rust GUI workspace
	cargo clippy --manifest-path tool/gui_rs/Cargo.toml --locked --workspace --all-targets -- -D warnings

test-gui-rs: ## Run Rust GUI workspace tests
	cargo test --manifest-path tool/gui_rs/Cargo.toml --locked --workspace

build-gui-rs: ## Build single-file release executable for Rust GUI
	cargo build --manifest-path tool/gui_rs/Cargo.toml --locked --release -p turna-gui

docs-install: ## Install OpenWiki site dependencies
	$(PYTHON) -m pip install -r requirements-docs.txt

docs-serve: ## Preview the OpenWiki site locally
	$(PYTHON) -m zensical serve

docs-build: ## Build the OpenWiki site with strict validation
	$(PYTHON) -m zensical build --strict

build-release: ## Build release artifacts for a given VERSION (e.g., make build-release VERSION=0.4.0-future4)
	$(PYTHON) tool/build_release.py --version $(VERSION)

build-release-smoke: ## Quick build smoke test (skips web, content validation, and the native .so build)
	# `--allow-version-mismatch` is required: `build_release.py` asserts that
	# --version agrees with pubspec.yaml (so shipped artifact names cannot
	# lie about the running build), and "ci-smoke" deliberately is not a
	# version. The smoke target only exercises the pipeline; it ships
	# nothing. `build-release` above keeps the strict assertion.
	$(PYTHON) tool/build_release.py --version ci-smoke --allow-version-mismatch --skip-web --skip-content-validation --skip-native

build-ohos: ## Build signed OHOS debug hap with fork SDK and generated-cache cleanup
	$(PYTHON) tool/build_ohos.py hap --debug

ci: format-check analyze test test-python lint-gui guard-gui test-gui lint-gui-rs test-gui-rs build-release-smoke ## Run the full local CI equivalent

clean: ## Clean build artifacts
	flutter clean && flutter pub get
