/* _Generic with a type name as controlling operand (C2y / GCC & Clang extension):
   no lvalue conversion, no qualifier stripping, no array/function decay. */

typedef const int c_int;

int main(void) {
    int fails = 0;

    if (_Generic(int, int: 1, default: 2) != 1) fails += 1;
    if (_Generic(const int, const int: 1, int: 2) != 1) fails += 2;
    if (_Generic(c_int, const int: 1, int: 2) != 1) fails += 4;
    if (_Generic(volatile int, volatile int: 1, int: 2) != 1) fails += 8;

    /* Arrays do not decay when controlling operand is a type name */
    if (_Generic(int[3], int[3]: 1, int *: 2, default: 3) != 1) fails += 16;
    if (_Generic(int[3], int[]: 1, int *: 2, default: 3) != 1) fails += 32;
    if (_Generic(int[], int[]: 1, int *: 2, default: 3) != 1) fails += 64;

    /* Incomplete void and function types */
    if (_Generic(void, void: 1, default: 2) != 1) fails += 128;
    if (_Generic(int(void), int(void): 1, default: 2) != 1) fails += 256;

    /* Qualified pointer type itself */
    if (_Generic(int *const, int *const: 1, int *: 2) != 1) fails += 512;

    return fails;
}
