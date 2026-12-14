/* GNU `__extension__` before every form gcc allows it: casts (of a
   function-pointer type included), unary operands, compound literals,
   statement expressions, `sizeof` operands, and declarations at file
   scope, inside blocks, as struct members, and in a `for` init. */
__extension__ typedef int myint;
__extension__ static int file_static = 3;

struct S {
    __extension__ int a;
    int b;
};

int seven(void) { return 7; }

int main(void)
{
    int fails = 0;
    int x = __extension__ -(-4);
    if (x != 4) fails += 1;
    int y = __extension__ ++x;
    if (y != 5) fails += 2;
    int z = __extension__ (int[]){10, 20}[1];
    if (z != 20) fails += 4;
    int w = (__extension__ (int[]){10, 20})[0];
    if (w != 10) fails += 8;
    int s = __extension__ ({ int t = 5; t + 1; });
    if (s != 6) fails += 16;
    int sz = sizeof(__extension__ (int)1) + sizeof(__extension__ seven());
    if (sz != 8) fails += 32;
    myint m = 1;
    if (m != 1) fails += 64;
    struct S st;
    st.a = 2;
    st.b = 3;
    if (st.a + st.b != 5) fails += 128;
    if (file_static != 3) fails += 256;
    __extension__ int block_decl = 9;
    if (block_decl != 9) fails += 512;
    int total = 0;
    for (__extension__ int i = 0; i < 3; i++) total += i;
    if (total != 3) fails += 1024;
    typedef int (*Fn)(void);
    Fn p = (__extension__ (Fn)(seven));
    if (!p || p() != 7) fails += 2048;
    return fails;
}
