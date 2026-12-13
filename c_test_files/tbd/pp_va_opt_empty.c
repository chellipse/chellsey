/* __VA_OPT__ must not expand when the variadic argument is omitted, empty,
   or expands to empty. gcc returns 0; chellsey returns 5. */
#define EMPTY
#define F(...) (0 __VA_OPT__(+ 1))
#define G(a, ...) (0 __VA_OPT__(+ 2))
int main(void) { return F() + G(1, ) + G(1, EMPTY); }
