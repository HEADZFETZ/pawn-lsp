au BufRead,BufNewFile *.pwn,*.pawn set filetype=pawn
" .inc is shared with other languages: only when the file looks like PAWN
au BufRead *.inc if join(getline(1, 200)) =~# '\v<(native|forward|stock|public)>|#\s*(try)?include\s*[<"]' | set filetype=pawn | endif
