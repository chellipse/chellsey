// error: `access` attribute has an invalid mode
void f(int *) __attribute__((access(unknown, 1)));
// ---
// error: `access` attribute references a non-object pointer parameter
void f(int) __attribute__((access(read_only, 1)));
// ---
// error: `access` size parameter is not an integer
void f(int *, int *) __attribute__((access(read_only, 1, 2)));
// ---
// error: `access` mode would write to a const-qualified object
void f(const int *) __attribute__((access(write_only, 1)));
