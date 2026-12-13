/* TokenOp::VaArgs drops separating commas when leading variadic arguments
   expand to empty. gcc returns 42; chellsey returns 99. */
#define EMPTY
#define PICK(a, b, c, ...) (c)
#define F(...) PICK(__VA_ARGS__, 99)
int main(void) { return F(EMPTY, EMPTY, 42); }
