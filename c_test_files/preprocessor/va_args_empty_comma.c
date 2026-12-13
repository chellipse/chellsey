/* __VA_ARGS__ preserves separating commas even when leading variadic arguments
   expand to nothing (6.10.5p12). */
#define EMPTY
#define PICK(a, b, c, ...) (c)
#define F(...) PICK(__VA_ARGS__, 99)
int main(void) { return F(EMPTY, EMPTY, 42); }
