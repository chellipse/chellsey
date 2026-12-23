// error: wrong number of arguments specified for `used` attribute
int object __attribute__((used(1)));
// ---
// error: wrong number of arguments specified for `unused` attribute
int object __attribute__((unused(1)));
// ---
// error: wrong number of arguments specified for `no_reorder` attribute
int object __attribute__((no_reorder(1)));
// ---
// error: wrong number of arguments specified for `externally_visible` attribute
int object __attribute__((externally_visible(1)));
// ---
// tbd: `naked` attribute is not yet supported
void trampoline(void) __attribute__((naked));
