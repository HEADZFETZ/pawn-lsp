# AGENTS.md

Guidance for coding agents (and humans) working in this repository.

## Project

`pawn-lsp` is a language server for PAWN (SA-MP / open.mp), written in Rust on `lsp-server` and `lsp-types`, plus
editor integrations:

| Path | What |
| --- | --- |
| `src/lexer.rs` | tokens, comments, strings, directives |
| `src/parser.rs` | declarations, includes, locals (not a full grammar) |
| `src/compiler.rs` | runs `pawncc` and parses its diagnostics |
| `src/main.rs` | the server: config, include resolution, all LSP requests |
| `tests/lsp.rs` | end-to-end tests that drive the binary over stdio |
| `editors/vim` | Vim/Neovim plugin: filetype detection, syntax, ftplugin |
| `editors/vscode` | VS Code extension (TypeScript): language client, TextMate grammar, settings |
| `.github/workflows/ci.yml` | tests, VSIX builds per platform, GitHub releases |

## Build and test

Rust (from the repository root):

```sh
cargo build
cargo test --locked
```

VS Code extension (from `editors/vscode`). Use **pnpm**, never npm or yarn; Node **26** (`.node-version`):

```sh
pnpm install
pnpm run typecheck
pnpm run test:unit                              # node:test, no VS Code needed
pnpm run server                                 # cargo build --release, copy the binary to server/
pnpm run test:integration                       # downloads VS Code, opens test/fixture, talks to server/
pnpm run package                                # pawn-lsp-<version>.vsix
```

Run the tests that cover what you changed before you commit. Integration tests need a display (`xvfb-run -a` on
Linux).

## Conventions

- Match the style of the surrounding code. Rust: comments explain why, not what; keep functions in `main.rs` grouped
  by request. TypeScript: `strict`, no new runtime dependencies without need (the extension is bundled by esbuild).
- Some rules exist once per editor and must stay in sync:
  - `.inc` detection: `editors/vim/ftdetect/pawn.vim` and `editors/vscode/src/incDetect.ts`
  - base highlighting: `editors/vim/syntax/pawn.vim` and `editors/vscode/syntaxes/pawn.tmLanguage.json`
  - server options: `Config` in `src/main.rs`, `editors/vscode/src/config.ts`, the `pawn.*` settings in
    `editors/vscode/package.json` and both READMEs
- Document user-visible changes in `README.md` (and `editors/vscode/README.md` for the extension).

## Versioning

[SemVer](https://semver.org). The version in `Cargo.toml`, `Cargo.lock` and `editors/vscode/package.json` is the next
planned release; CI writes the real version into all three with `editors/vscode/scripts/set-version.mjs`:

- pull requests: `<version>-pr.<number>.<UTC yyyyMMddHHmmss>`, temporary VSIX artifacts
- pushes to `master`: `<version>-dev.<UTC yyyyMMddHHmmss>`, temporary VSIX artifacts
- tags `vX.Y.Z` (or `vX.Y.Z-rc.N` etc.): that version, VSIX packages attached to a GitHub release (prerelease when
  the version has a `-` part)

After a release, bump the version in the three files to the next planned one in a `chore(release): ...` commit.

## Commits

Use [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/):

```
<type>(<scope>): <summary>

<body: why, not what>

<footer: BREAKING CHANGE: ..., Refs #123>
```

- Types: `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `build`, `ci`, `chore`, `style`, `revert`.
- Scopes (optional): `lexer`, `parser`, `compiler`, `server`, `semantic`, `vim`, `vscode`, `ci`, `release`.
- Summary in the imperative, lower case, no trailing period, ideally under 72 characters:
  `fix(parser): keep enum members after preprocessor lines`.
- Breaking changes: `!` after the type/scope (`feat(server)!: ...`) and a `BREAKING CHANGE:` footer.
- One logical change per commit; tests and docs for a change go in the same commit or right after it.

## Pull requests

Open pull requests as **drafts** and mark them ready for review when they are done: CodeRabbit reviews only
non-draft pull requests. The title follows the commit format above.
