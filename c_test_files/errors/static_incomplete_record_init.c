// error: storage size of `s` isn't known
/* An incomplete struct with static storage duration and a braced
   initializer panics in sema's initializer flattening (`layout_of`
   expects a complete layout) instead of being rejected, as the same
   declaration without an initializer (or at block scope) already is. */
struct S s = {};
// ---
// error: storage size of `u` isn't known
union U u = {};
// ---
// error: storage size of `x` isn't known
struct s;
extern struct s x = {1};
int main(void) { return 0; }
// ---
// error: storage size of `s` isn't known
int main(void) { static struct S s = {}; return 0; }
// ---
// error: storage size of `ap4` isn't known
_Atomic struct Pair4 ap4 = { 11, 22 };
// ---
// error: storage size of `u` isn't known
_Atomic union U u = { 1 };
// ---
// error: storage size of `s` isn't known
int main(void) { static _Atomic struct S s = { 1 }; return 0; }
// ---
// error: storage size of `x` isn't known
struct S;
extern _Atomic struct S x = { 1 };
int main(void) { return 0; }
// ---
// error: storage size of `s` isn't known
struct S;
void f(void) { static _Atomic struct S s; }
int main(void) { return 0; }
// ---
// error: storage size of `s` isn't known
struct S;
void f(void) { static struct S s; }
int main(void) { return 0; }
// ---
// error: storage size of `s` isn't known
struct S;
static _Atomic struct S s;
int main(void) { return 0; }
// ---
// error: storage size of `u` isn't known
union U;
void f(void) { static _Atomic union U u; }
int main(void) { return 0; }
