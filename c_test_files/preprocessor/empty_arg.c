/* Empty arguments must not inject the following `,` or `)` as phantom tokens. */
#define PICK2(a, b, ...) (b + 0)
#define TEST(a, b, c) PICK2(10 b 20, 30, 40)
int main(void) { return TEST(1, , 3); }
