//! Which shell commands the hold catches. Generic shapes of what agents
//! type, by kind. The hit rate is printed with `--nocapture`.

use overhead_core::category::Category::{self, Build, PackageInstall, TestRunner, TypeCheck};
use overhead_core::hold::classify;

const TESTS: &[&str] = &[
    "npx vitest run",
    "npx vitest",
    "npx vitest run src/services/billing",
    "npx vitest run src/utils --reporter=dot",
    "npm test",
    "npm test -- --run",
    "npm run test",
    "npm run test:unit",
    "npm run test -- src/api",
    "pnpm test",
    "pnpm vitest run",
    "pnpm --filter web test",
    "pnpm -F api vitest run src/routes",
    "pnpm exec vitest run",
    "pnpm dlx vitest run",
    "yarn test",
    "yarn jest src/components",
    "yarn vitest run",
    "bun test",
    "bunx vitest run",
    "npm run vitest -- run",
    "cd api && npx vitest run src/services",
    "cd /Users/dev/code/acme-api && npm test 2>&1 | tail -40",
    "CI=1 npx vitest run",
    "NODE_OPTIONS=--max-old-space-size=4096 npx vitest run",
    "timeout 600 npx vitest run src/workers",
    "npx jest --runInBand",
    "npx playwright test",
    "npx playwright test e2e/login.spec.ts",
    "cargo test",
    "cargo test --workspace --locked",
    "cargo +nightly test -p acme-core",
    "cargo nextest run",
    "go test ./...",
    "go test -run TestCheckout ./internal/billing",
    "pytest",
    "python -m pytest tests/unit",
    "uv run pytest -x",
    "poetry run pytest",
    "bash -lc \"npx vitest run src/api\"",
    "sh -c 'npm test'",
    "sudo npm test",
];

const TYPE_CHECKS: &[&str] = &[
    "npx tsc --noEmit",
    "npx tsc --noEmit -p tsconfig.json",
    "npx tsc -b",
    "npm run typecheck",
    "npm run type-check",
    "npm run typecheck -- --pretty false",
    "pnpm typecheck",
    "pnpm tsc --noEmit",
    "pnpm -r typecheck",
    "pnpm --filter web typecheck",
    "pnpm exec tsc --noEmit",
    "yarn tsc --noEmit",
    "yarn typecheck",
    "bun run typecheck",
    "bunx tsc --noEmit",
    "npx tsgo --noEmit",
    "npx vue-tsc --noEmit",
    "npx svelte-check --tsconfig ./tsconfig.json",
    "npm run check:types",
    "cd front && npx tsc --noEmit",
    "cd /Users/dev/code/acme-api && npm run typecheck 2>&1 | head -50",
    "timeout 900 npx tsc --noEmit",
    "NODE_OPTIONS=--max-old-space-size=8192 npx tsc --noEmit",
    "npx tsc --noEmit | grep error",
    "cargo check",
    "cargo check --workspace --all-targets",
    "cargo clippy --workspace --all-targets -- -D warnings",
    "cargo +nightly clippy",
    "mypy src",
    "python -m mypy .",
    "uv run mypy src",
    "pyright",
    "npx pyright",
    "bash -c 'npx tsc --noEmit'",
    "zsh -lc \"npm run typecheck\"",
    "sudo -E npx tsc --noEmit",
    "node node_modules/typescript/bin/tsc --noEmit",
    "./node_modules/.bin/tsc --noEmit",
    "npx --yes tsc --noEmit",
    "npm exec tsc -- --noEmit",
];

const BUILDS: &[&str] = &[
    "npm run build",
    "npm run build -- --mode production",
    "pnpm build",
    "pnpm --filter web build",
    "pnpm -r build",
    "yarn build",
    "bun run build",
    "npx vite build",
    "npx next build",
    "npx webpack --mode production",
    "npx rollup -c",
    "npx esbuild src/index.ts --bundle --outfile=dist/out.js",
    "npx tsup",
    "npx turbo run build",
    "turbo build",
    "npm run lint",
    "npm run lint -- --fix",
    "pnpm lint",
    "npx eslint .",
    "npx eslint src --ext .ts",
    "npx oxlint",
    "npx biome check .",
    "cargo build",
    "cargo build --release",
    "cargo +nightly build",
    "cargo doc --no-deps",
    "go build ./...",
    "go vet ./...",
    "make",
    "make -j8",
    "make build",
    "cmake --build build",
    "ninja -C build",
    "./gradlew build",
    "gradle assemble",
    "cd web && npm run build",
    "bash -lc 'npm run build'",
    "sudo make install",
    "NODE_ENV=production npm run build",
    "timeout 300 npm run build 2>&1 | tail",
];

const INSTALLS: &[&str] = &[
    "npm install",
    "npm i",
    "npm ci",
    "npm install --save-dev vitest",
    "npm i -D @types/node",
    "npm install lodash",
    "pnpm install",
    "pnpm i",
    "pnpm install --frozen-lockfile",
    "pnpm add zod",
    "pnpm add -D typescript",
    "pnpm --filter web add react",
    "yarn",
    "yarn install",
    "yarn install --immutable",
    "yarn add express",
    "bun install",
    "bun add hono",
    "pip install -r requirements.txt",
    "pip3 install requests",
    "python -m pip install -e .",
    "uv sync",
    "uv pip install -r requirements.txt",
    "poetry install",
    "cargo fetch",
    "cargo install cargo-nextest",
    "go mod download",
    "go get github.com/acme/lib@latest",
    "brew install jq",
    "cd api && npm ci",
    "cd /Users/dev/code/acme-api && pnpm install",
    "CI=1 npm ci",
    "npm ci --ignore-scripts",
    "bash -lc 'npm install'",
    "sudo npm install -g pnpm",
    "npm install 2>&1 | tail -5",
    "timeout 600 npm ci",
    "pnpm install --prefer-offline",
    "yarn add -D vitest",
    "npm update",
];

const LIGHT: &[&str] = &[
    "git status",
    "git commit -m \"fix; npm test\"",
    "git commit -m 'run cargo test later'",
    "echo 'npx vitest run'",
    "ls -la",
    "cat package.json",
    "grep -rn vitest src",
    "npm run dev",
    "npm start",
    "npx vitest --watch",
    "npm run test:watch",
    "npx tsc --watch",
    "npx tsc -w --noEmit",
    "cargo watch -x test",
    "pnpm dev",
    "npx jest --watch",
    "node scripts/seed.js",
    "python manage.py runserver",
    "docker compose up -d",
    "gh pr view 12",
    "npm --version",
    "npx vitest --version",
    "rg 'npm test' docs",
];

fn misses(commands: &[&str], want: Option<Category>) -> Vec<String> {
    commands
        .iter()
        .filter(|c| classify(c).map(|h| h.category) != want)
        .map(|c| (*c).to_owned())
        .collect()
}

#[test]
fn the_hold_catches_heavy_commands_and_only_them() {
    let tables: [(&str, &[&str], Option<Category>); 5] = [
        ("test runs", TESTS, Some(TestRunner)),
        ("type-checks", TYPE_CHECKS, Some(TypeCheck)),
        ("builds and lints", BUILDS, Some(Build)),
        ("installs", INSTALLS, Some(PackageInstall)),
        ("light commands", LIGHT, None),
    ];
    let mut wrong = Vec::new();
    let mut total = 0;
    for (name, commands, want) in tables {
        let missed = misses(commands, want);
        println!(
            "{name}: {} of {} right",
            commands.len() - missed.len(),
            commands.len()
        );
        total += commands.len();
        wrong.extend(missed.into_iter().map(|c| format!("{name}: {c}")));
    }
    println!("overall: {} of {total} right", total - wrong.len());
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn verbose_flags_and_redirections_dont_change_the_answer() {
    for heavy in [
        "pytest -v tests/",
        "go test -v ./...",
        "cargo test -v",
        "cargo build -v",
    ] {
        assert!(classify(heavy).is_some(), "{heavy}");
    }
    for light in ["npx vitest --version", "cargo --version", "pytest --help"] {
        assert!(classify(light).is_none(), "{light}");
    }
    // The hook and the watcher must name a command the same way.
    let process: Vec<String> = ["node", "/x/node_modules/.bin/tsc", "--noEmit"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    let watcher = overhead_core::jobs::normalize(&process);
    for typed in [
        "npx tsc --noEmit 2>&1 | tail -20",
        "npx tsc --noEmit > out.txt",
        "npx tsc --noEmit 2>/dev/null",
        "(cd api && npx tsc --noEmit)",
    ] {
        let heavy = classify(typed).expect("heavy");
        assert_eq!(heavy.command, watcher, "{typed}");
    }
    // A backslash inside single quotes is just a backslash.
    assert_eq!(
        classify("echo 'a\\' ; npm test").map(|h| h.category),
        Some(TestRunner)
    );
}
