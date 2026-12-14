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
  " declarations at a line start, SA-MP/open.mp headers or a Float: tag; bare words like `new` or `enum`
  " also appear in C, TableGen or comments
  if l:head =~# '\v(^|\n)\s*(native|forward|stock|public)\s+(\k+:)?[A-Za-z_@][A-Za-z0-9_@]*\s*\('
        \ || l:head =~# '\v#\s*(try)?include\s*[<"](a_samp|a_npc|open\.mp|omp)>'
        \ || l:head =~# '\v<Float:\k'
    set filetype=pawn
  endif
endfunction
