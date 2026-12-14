// error: storage size of `s` isn't known
/* An incomplete struct with static storage duration and a braced
   initializer panics in sema's initializer flattening (`layout_of`
   expects a complete layout) instead of being rejected, as the same
   declaration without an initializer (or at block scope) already is. */
struct S s = {};
// ---
// error: storage size of `u` isn't known
union U u = {};
