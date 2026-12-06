# Turna build automation.
# Run `make help` to list targets.

.PHONY: help gen format-check analyze test test-python lint-gui guard-gui test-gui build-release build-release-smoke ci clean

help: ## Show this help
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | \
		awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-20s\033[0m %s\n", $$1, $$2}'

gen: ## Run build_runner (routes, freezed, json_serializable, drift, injectable)
	flutter pub run build_runner build --delete-conflicting-outputs

analyze: ## Static analysis
	flutter analyze

format-check: ## Fail if any Dart file is not dart-format clean
	dart format --output=none --set-exit-if-changed lib test

test: ## Run Dart tests
	flutter test

test-python: ## Run Python tool tests (with per-module timeout)
	python3 tool/run_python_tests.py --timeout 15

lint-gui: ## Lint the GUI editor with ruff (src and tests)
	python3 -m ruff check tool/gui

guard-gui: ## Enforce tool/gui layering + ratchet contract (see tool/gui/docs/ai_refactor_contract.md)
	python3 tool/gui/tool/check_ai_boundaries.py \
		--fail-private --fail-dialogs-app --fail-backend-app \
		--fail-backend-ui --fail-backend-qt --fail-dialogs-pipeline \
		--fail-undeclared-host-access \
		--fail-course-cli-binding
	# Numeric ratchet baselines live in tool/gui/tool/guard_limits.json
	# (single source; CLI flags override for one-off experiments only).
	# --fail-app-dialogs is deliberately NOT enabled: the contract treats
	# application -> dialogs as known debt (13 edges, composition-root only).
	# Its ceiling is enforced via max_app_dialogs_imports instead.
	python3 tool/gui/tool/gen_module_tree.py --check
	python3 tool/gui/tool/check_docs_index.py --quiet

test-gui: ## Run GUI editor tests (full tier, one subprocess per module)
	cd tool/gui && python3 run_gui_tests.py full -j 4

build-release: ## Build release artifacts for a given VERSION (e.g., make build-release VERSION=0.4.0-future4)
	python3 tool/build_release.py --version $(VERSION)

build-release-smoke: ## Quick build smoke test (skips web, content validation, and the native .so build)
	# `--allow-version-mismatch` is required: `build_release.py` asserts that
	# --version agrees with pubspec.yaml (so shipped artifact names cannot
	# lie about the running build), and "ci-smoke" deliberately is not a
	# version. The smoke target only exercises the pipeline; it ships
	# nothing. `build-release` above keeps the strict assertion.
	python3 tool/build_release.py --version ci-smoke --allow-version-mismatch --skip-web --skip-content-validation --skip-native

ci: format-check analyze test test-python lint-gui guard-gui test-gui build-release-smoke ## Run the full local CI equivalent

clean: ## Clean build artifacts
	flutter clean && flutter pub get