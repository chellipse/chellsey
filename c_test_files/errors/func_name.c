// error: `__func__` is not defined outside of function scope
const char *p = __func__;
int main(void) { return p[0]; }
// ---
// error: `__PRETTY_FUNCTION__` is not defined outside of function scope
const char *p = __PRETTY_FUNCTION__;
int main(void) { return p[0]; }
// ---
// error: assignment of read-only lvalue of type `const char`
int main(void) { __func__[0] = 120; return 0; }
// ---
// error: array type `const char[5]` is not assignable
int main(void) { __func__++; return 0; }
