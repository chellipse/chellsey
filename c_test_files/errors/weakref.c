// error: must have static linkage
extern int object __attribute__((weakref("target")));
// ---
// error: must have static linkage
int function(void) __attribute__((weakref("target")));
// ---
// error: defined both normally and as an alias
static int object __attribute__((weakref("target"))) = 1;
