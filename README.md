<img src="assets/icon.svg" width="64" height="64" alt="">

# PAWN LSP

Language server for [PAWN](https://sampwiki.blast.hk/wiki/PAWN_for_Beginners) (SA-MP / open.mp), written in Rust.
Works with any LSP client: Neovim, Vim, Helix, VS Code, ...

## Features

| Feature | Notes |
| --- | --- |
| Completion | functions, natives, macros, enums, globals, locals/params in scope, keywords, `#` directives |
| Hover | signature + doc comment (`///`, `/** */`, pawndoc XML rendered as markdown) |
| Go to definition | across `#include`s, locals and parameters |
| References | in the file, its includes, the main file and other open files |
| Highlight | other occurrences of the symbol under the cursor |
| Rename | across the project; refuses natives and `public` functions (called by name), invalid names and clashes; also renames matches in `#define`/`#if` lines and warns about them |
| Workspace symbols | find any function, macro, enum or global by (fuzzy) name |
| Signature help | active parameter while typing a call |
| Document symbols | outline incl. enum members |
| Inlay hints | parameter names before call arguments (`SendClientMessage(playerid, color: -1, msg: "hi")`) |
| Folding | `{ }` blocks and `/* */` comments |
| Semantic highlighting | natives vs. own functions, macros, enum members, tags, globals vs. locals vs. parameters (knows everything from your includes); files with more than 50k tokens only get natives, macros and enum members, because Neovim 0.11 rebuilds the whole token list on every update |
| Diagnostics | unterminated strings/comments, unbalanced brackets, missing include files, and **real compiler errors via `pawncc` on save** (optional) |

Includes are resolved like the compiler: `"file"` relative to the current file first, `<file>` via the include paths;
extensions `.inc`, `.p`, `.pawn`, `.pwn` are tried.
Default include paths (if they exist): `<root>/include`, `<root>/pawno/include`, `<root>/qawno/include`, `<root>/dependencies/*` (sampctl).

## Build

```sh
cargo install --path .     # installs `pawn-lsp` into ~/.cargo/bin
```

## Configuration (`initializationOptions`)

```json
{
  "includePaths": ["include", "C:/samp/pawno/include"],
  "mainFile": "gamemodes/gm.pwn",
  "compiler": {
    "path": "pawncc",
    "args": ["-;+", "-(+", "-d3"],
    "main": "gamemodes/gm.pwn"
  }
}
```

- `includePaths`: relative paths are relative to the workspace root.
- `mainFile`: the gamemode that includes everything. Its symbols are visible in every file, so a module opened on
  its own still knows the rest of the project. Detected when unset: `compiler.main`, open.mp `config.json`
  (`pawn.main_scripts`), `server.cfg` (`gamemode0`), sampctl `pawn.json` (`entry`).
- `compiler` (optional): runs on save in the background (the editor stays responsive; a newer save cancels the
  running compile). Without `main`, the saved `.pwn` is compiled; saving an `.inc` compiles the main file. A `path` with a slash (`pawno/pawncc.exe`) is relative to the workspace root, a bare name is
  looked up in `PATH`. `-i` include paths and `-o<tmp>` are added automatically; the `.amx` goes to the temp dir
  and is deleted, your build output is never touched.

## Syntax highlighting (Vim and Neovim)

`editors/vim` is a small plugin: filetype detection (`*.pwn`, `*.pawn`, and `*.inc` inside `pawno/`, `qawno/`, `gamemodes/`, `filterscripts/`, `dependencies/` or that read like PAWN),
syntax file (keywords, tags like `Float:`, strings with `%d` format specifiers and `{FF0000}` colour codes, `%0` macro
arguments, preprocessor) and `commentstring`. It works without the LSP; the semantic tokens of pawn-lsp refine it.

```lua
vim.opt.rtp:append('/path/to/pawn-lsp/editors/vim')          -- Neovim
-- lazy.nvim: { dir = '/path/to/pawn-lsp/editors/vim' }
```

```vim
set rtp+=/path/to/pawn-lsp/editors/vim                        " Vim (before `filetype plugin on`)
```

## Neovim (0.11+)

```lua
vim.lsp.config('pawn_lsp', {
  cmd = { 'pawn-lsp' },
  filetypes = { 'pawn' },
  root_markers = { 'pawn.json', 'server.cfg', 'config.json', '.git' },
  init_options = {
    includePaths = { 'include', 'pawno/include' },
    -- compiler = { path = 'pawncc', args = { '-;+', '-(+' } },
  },
})
vim.lsp.enable('pawn_lsp')

-- optional
vim.lsp.inlay_hint.enable(true)
vim.api.nvim_create_autocmd('FileType', { pattern = 'pawn', callback = function()
  vim.wo.foldmethod, vim.wo.foldexpr = 'expr', 'v:lua.vim.lsp.foldexpr()'
end })
```

Older Neovim: same table via `vim.lsp.start({ name = 'pawn_lsp', cmd = { 'pawn-lsp' }, root_dir = vim.fs.root(0, { '.git' }), init_options = {...} })`
in a `FileType pawn` autocmd.

## Vim

[vim-lsp](https://github.com/prabirshrestha/vim-lsp):

```vim
au User lsp_setup call lsp#register_server({
    \ 'name': 'pawn-lsp',
    \ 'cmd': ['pawn-lsp'],
    \ 'allowlist': ['pawn'],
    \ 'initialization_options': {'includePaths': ['include', 'pawno/include']},
    \ })
```

[coc.nvim](https://github.com/neoclide/coc.nvim) `coc-settings.json`:

```json
{
  "languageserver": {
    "pawn": {
      "command": "pawn-lsp",
      "filetypes": ["pawn"],
      "rootPatterns": ["pawn.json", ".git"],
      "initializationOptions": { "includePaths": ["include", "pawno/include"] }
    }
  }
}
```

## Development

```sh
cargo test                                                      # unit + end-to-end over stdio
PAWN_INCLUDE_DIR=/path/to/include cargo test -- --ignored --nocapture   # parse real includes
```

Limits: the parser extracts declarations, it is not a full PAWN grammar. Heavy macro libraries (YSI `hook`, `task`, ...)
are recognised only partly; both branches of `#if/#else` are parsed. Use the `compiler` option for exact errors.

Created in [T3 Code](https://t3.codes).
