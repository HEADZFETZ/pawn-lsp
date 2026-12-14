// `.inc` is shared with other languages (assembly, PHP, Pascal, ...). Same rule as editors/vim/ftdetect/pawn.vim:
// PAWN when the file sits in a PAWN project folder or its head reads like PAWN.

const PROJECT_DIR = /[\\/](pawno|qawno|gamemodes|filterscripts|dependencies)[\\/]/i;
// assembler directives and PHP tags
const OTHER_LANGUAGE = /#\s*(declare|local|macro)\b|<\?php/;
// declarations at a line start; bare words like `new` or `enum` also appear in C, TableGen or comments
// [ \t] and not \s: Vim's \s does not cross line breaks
const DECLARATION = /(^|\n)[ \t]*(native|forward|stock|public)[ \t]+([A-Za-z_@][A-Za-z0-9_@]*:)?[A-Za-z_@][A-Za-z0-9_@]*[ \t]*\(/;
const SAMP_HEADER = /#\s*(try)?include\s*[<"](a_samp|a_npc|open\.mp|omp)\b/;
const FLOAT_TAG = /\bFloat:[A-Za-z0-9_@]/;

/** Lines of the file head that are looked at, like the Vim plugin. */
export const HEAD_LINES = 200;

export function isPawnInclude(path: string, head: string): boolean {
  if (!/\.inc$/i.test(path)) {
    return false;
  }
  if (PROJECT_DIR.test(path)) {
    return true;
  }
  if (OTHER_LANGUAGE.test(head)) {
    return false;
  }
  return DECLARATION.test(head) || SAMP_HEADER.test(head) || FLOAT_TAG.test(head);
}
