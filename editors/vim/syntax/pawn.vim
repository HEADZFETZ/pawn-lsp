" Vim syntax file
" Language: PAWN (SA-MP / open.mp)
" Base colours; pawn-lsp adds semantic tokens (natives, macros, enum members, ...) on top.

if exists('b:current_syntax')
  finish
endif

syn keyword pawnStatement  if else switch case default for while do break continue return goto exit sleep state assert
syn keyword pawnStorage    new static stock public native forward const enum operator
syn keyword pawnOperator   sizeof tagof defined char
syn keyword pawnBoolean    true false
syn keyword pawnTodo       contained TODO FIXME XXX NOTE HACK

" Float:x, bool:y, Text3D:z (not ::)
syn match pawnTag      "\<[A-Za-z_@][A-Za-z0-9_@]*\ze:[^:]"
syn match pawnFunction "\<[A-Za-z_@][A-Za-z0-9_@]*\ze\s*("

syn match pawnNumber "\<\d[0-9_]*\%(\.\d\+\%([eE][-+]\=\d\+\)\=\)\=\>"
syn match pawnNumber "\<0x[0-9A-Fa-f_]\+\>"
syn match pawnNumber "\<0b[01_]\+\>"

" \0 is one of the numeric escapes \ddd;
syn match  pawnEscape contained "\\\%([nrtab\\"'%]\|x\x\+;\=\|\d\+;\=\)"
syn match  pawnFormat contained "%[-+ 0#]*\%(\d\+\|\*\)\=\%(\.\d\+\)\=[dsifxcbqeuh%]"
" SA-MP colour embedding: {FF0000}
syn match  pawnColor  contained "{\x\{6}}"
syn region pawnString start=+"+ skip=+\\\\\|\\"\|\\$+ end=+"\|$+ contains=pawnEscape,pawnFormat,pawnColor,@Spell
syn match  pawnChar   "'\%(\\.\|[^\\']\)\{-1,4}'"

syn region pawnComment     start="/\*" end="\*/" contains=pawnTodo,@Spell
syn sync ccomment pawnComment
syn match  pawnLineComment "//.*$" contains=pawnTodo,@Spell

syn match pawnPreProc  "^\s*#\s*\%(define\|undef\|if\|elseif\|else\|endif\|endinput\|error\|warning\|pragma\|assert\|emit\|line\|section\|file\)\>"
syn match pawnInclude  "^\s*#\s*\%(try\)\=include\>" nextgroup=pawnIncluded skipwhite
syn match pawnIncluded contained "<[^>]*>\|\"[^\"]*\"\|\S\+"
" %0..%9 in macro definitions
syn match pawnMacroArg "%\d"

hi def link pawnStatement   Statement
hi def link pawnStorage     StorageClass
hi def link pawnOperator    Operator
hi def link pawnBoolean     Boolean
hi def link pawnTodo        Todo
hi def link pawnTag         Type
hi def link pawnFunction    Function
hi def link pawnNumber      Number
hi def link pawnEscape      SpecialChar
hi def link pawnFormat      SpecialChar
hi def link pawnColor       Special
hi def link pawnString      String
hi def link pawnChar        Character
hi def link pawnComment     Comment
hi def link pawnLineComment Comment
hi def link pawnPreProc     PreProc
hi def link pawnInclude     Include
hi def link pawnIncluded    String
hi def link pawnMacroArg    Identifier

let b:current_syntax = 'pawn'
