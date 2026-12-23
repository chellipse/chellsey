// error: `ifunc` attribute requires a string literal
int selected(void) __attribute__((ifunc(1)));
// ---
// error: cannot be defined ifunc
int selected(void) __attribute__((weak, ifunc("resolve")));
// ---
// error: conflicting alias and ifunc attributes
int selected(void) __attribute__((ifunc("resolve"), alias("resolve")));
