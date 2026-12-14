// error: incomplete type `enum E`
/* An incomplete enum (no enumerators, no fixed underlying type) with
   static storage duration and an initializer panics in sema
   (`scalar_ty_of` expects a complete enum) instead of being rejected,
   as the same declaration without an initializer (or at block scope)
   already is. */
enum E e = 65;
// ---
// error: incomplete type `enum E`
enum E e = {65};
int main(void) { return 0; }
