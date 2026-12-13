/* extract_args turns an empty middle argument into `,` (and empty trailing
   argument into `)`), shifting PICK2's arguments from 30 to 20. */
#define PICK2(a, b, ...) (b + 0)
#define TEST(a, b, c) PICK2(10 b 20, 30, 40)
int main(void) { return TEST(1, , 3); }
