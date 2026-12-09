.PHONY: frontend release package test e2e smoke install check

frontend:
	cd frontend && npm ci && npm run build

release: frontend
	cargo build --release -p nanopanel-web-api -p nanopanel-root-agent

package:
	./scripts/package.sh

test:
	cargo test --workspace
	cd frontend && npm run typecheck

e2e: frontend
	cd frontend && npx playwright test

check: test e2e

install: release
	sudo ./scripts/install.sh

smoke:
	sudo ./scripts/smoke.sh
