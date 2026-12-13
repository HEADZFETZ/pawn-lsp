au BufRead,BufNewFile *.pwn,*.pawn set filetype=pawn
" .inc is shared with other languages: PAWN when it sits in a PAWN project folder or reads like PAWN
au BufRead,BufNewFile *.inc call s:DetectInc()

function! s:DetectInc() abort
  if expand('<afile>:p') =~? '\v[\/](pawno|qawno|gamemodes|filterscripts|dependencies)[\/]'
    set filetype=pawn
    return
  endif
  let l:head = join(getline(1, 200), "\n")
  if l:head =~# '\v#\s*(declare|local|macro)>|\<\?php'
    return
  endif
  if l:head =~# '\v<(native|forward|stock|public|new|enum)>|<playerid>|#\s*(try)?include\s*[<"]'
    set filetype=pawn
  endif
endfunction
