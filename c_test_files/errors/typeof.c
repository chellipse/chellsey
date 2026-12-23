// error: `typeof` applied to a bit-field
// std: gnu17
struct S { unsigned bits : 3; } s;
typeof(s.bits) x;
// ---
// error: assignment of read-only lvalue
// std: c23
int main(void) { typeof(const int) x = 0; x = 1; }
// ---
// error: two base types in one specifier run
// std: gnu17
unsigned typeof(1) x;
