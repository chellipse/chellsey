// error: `__auto_type` declaration requires an initializer
// std: gnu17
int f(void) { __auto_type x; return 0; }
// ---
// error: `__auto_type` declaration must have a single declarator
// std: gnu17
int f(void) { __auto_type x = 1, y = 2; return x + y; }
// ---
// error: `__auto_type` declarator must be a plain identifier
// std: gnu17
int f(void) { __auto_type *x = (int *)0; return x != 0; }
// ---
// error: a braced list is not allowed
// std: gnu17
int f(void) { __auto_type x = {1}; return x; }
// ---
// error: `__auto_type` used with a bit-field initializer
// std: gnu17
int f(void) { struct { unsigned bit : 1; } s = {1}; __auto_type x = s.bit; return x; }
// ---
// error: use of undeclared identifier `x`
// std: gnu17
int f(void) { __auto_type x = x; return x; }
