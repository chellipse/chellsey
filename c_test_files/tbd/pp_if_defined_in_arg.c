/* resolve_defined runs before macro expansion, wrongly rejecting `defined`
   passed as an argument to a macro in `#if`. */
#define IGNORE(x) 1
#if IGNORE(defined)
int main(void) { return 42; }
#else
int main(void) { return 0; }
#endif
