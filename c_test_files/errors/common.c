// error: wrong number of arguments specified for `common` attribute
int object __attribute__((common(1)));
// ---
// error: wrong number of arguments specified for `nocommon` attribute
int object __attribute__((nocommon(1)));
