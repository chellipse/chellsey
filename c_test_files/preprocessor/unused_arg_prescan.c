/* Unused macro arguments must not be prescanned (6.10.5.1p1). */
#define DROP(x) 42
#define NEED2(a, b) ((a) + (b))
int main(void) { return DROP(NEED2(1)); }
