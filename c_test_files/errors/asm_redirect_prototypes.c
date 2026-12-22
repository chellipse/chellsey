// error: conflicting declaration of `old`
extern int old(int *) __asm__("target");
extern long old(int *);
// ---
// error: `old` takes 1 argument(s), but 2 given
extern int target(int, int);
extern long old(int) __asm__("target");
long test(void) { return old(1, 2); }
