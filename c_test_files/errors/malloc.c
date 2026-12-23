// error: `malloc` attribute argument 1 does not name a function
int object;
void *f(void) __attribute__((malloc(object)));
// ---
// error: wrong number of arguments specified for `malloc` attribute
void release(void *);
void *f(void) __attribute__((malloc(release, 1, 2)));
