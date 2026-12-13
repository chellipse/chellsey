/* Named parameters and repeated __VA_ARGS__ inside __VA_OPT__ are substituted. */
#define F(a, ...) (0 __VA_OPT__(+ a + __VA_ARGS__ + __VA_ARGS__))
int main(void) { return F(10, 16); }
