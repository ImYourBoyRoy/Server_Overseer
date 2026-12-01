PYTHON ?= python3

.PHONY: test lint compat pyz screenshots check clean

test:
	$(PYTHON) -m unittest discover -s tests -v

lint:
	$(PYTHON) -m ruff check src tests

# Syntax must stay valid for the oldest supported Python (3.8).
compat:
	$(PYTHON) -c "import ast, pathlib, sys; [ast.parse(p.read_text(), feature_version=(3, 8)) for p in pathlib.Path('.').glob('**/*.py') if 'dist' not in p.parts]; print('py3.8 syntax ok')"

pyz:
	$(PYTHON) scripts/build_pyz.py

# Re-render docs/assets/*.svg from the real CLI against a scripted demo host.
screenshots:
	$(PYTHON) scripts/make_screenshots.py

check: compat test pyz
	./dist/update-clean --version

clean:
	rm -rf dist build *.egg-info src/*.egg-info
	find . -name __pycache__ -type d -prune -exec rm -rf {} +
