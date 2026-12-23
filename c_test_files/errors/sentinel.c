// error: wrong number of arguments specified for `sentinel` attribute
int collect(int first, ...) __attribute__((sentinel(1, 2)));
