# PAWN LSP for VS Code

PAWN (SA-MP / open.mp) support for VS Code, powered by [pawn-lsp](https://github.com/hnstcK/pawn-lsp).

- Syntax highlighting for `.pwn`, `.pawn` and `.inc` (format specifiers, `{FF0000}` colour codes, tags, preprocessor)
- Completion, hover with doc comments, signature help and parameter inlay hints
- Go to definition and references across `#include`s, document and workspace symbols
- Rename with safety checks, highlight, folding
- Semantic highlighting: natives vs. own functions, macros, enum members, tags, globals, locals, parameters
- Diagnostics from the parser and, optionally, from `pawncc` on save

`.inc` files in `pawno/`, `qawno/`, `gamemodes/`, `filterscripts/` or `dependencies/` open as PAWN. Other `.inc`
files switch to PAWN when they read like PAWN (`native`/`forward`/`stock`/`public` declarations, `a_samp`/`open.mp`
includes, `Float:` tags); turn that off with `pawn.detectIncludeFiles`.

## Server

Release builds of the extension bundle `pawn-lsp` for their platform. Without a bundled binary the extension looks for
`pawn-lsp` in `PATH` and in `~/.cargo/bin` (`cargo install --path .` in the repository), or uses `pawn.server.path`.

## Settings

| Setting | Server option | Notes |
| --- | --- | --- |
| `pawn.includePaths` | `includePaths` | extra include folders, relative to the workspace root |
| `pawn.mainFile` | `mainFile` | the gamemode that includes everything; detected when empty |
| `pawn.compiler.path` | `compiler.path` | `pawncc` to run on save; empty turns compiler diagnostics off |
| `pawn.compiler.args` | `compiler.args` | e.g. `["-;+", "-(+", "-d3"]` |
| `pawn.compiler.main` | `compiler.main` | file to compile on save |
| `pawn.server.path` | | `pawn-lsp` executable |
| `pawn.detectIncludeFiles` | | switch PAWN-like `.inc` files to PAWN |
| `pawn.trace.server` | | log LSP traffic to the `PAWN LSP` output |

The server reads its options on start; changing them restarts it. With several workspace folders the first one is
the project root. Commands: **PAWN: Restart Language Server**, **PAWN: Show Output**.

```jsonc
// .vscode/settings.json
{
  "pawn.includePaths": ["include", "pawno/include"],
  "pawn.compiler.path": "pawno/pawncc.exe",
  "pawn.compiler.args": ["-;+", "-(+", "-d3"]
}
```

See the [repository README](https://github.com/hnstcK/pawn-lsp#readme) for how the server resolves includes and
picks the file to compile.
