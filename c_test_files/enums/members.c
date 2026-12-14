struct S {
    enum E { A = 4 } e;
    int n;
    enum { B = 9 } anon;
    enum F : unsigned char { C = 65 } fixed;
};
enum G { D = 3 };
struct T {
    enum G g;
    int a[2];
};
int main(void) {
    struct S s = { A, 2, B, C };
    if (s.e != 4 || s.n != 2 || s.anon != 9) return 1;
    if (s.fixed != 65 || sizeof(s.fixed) != 1) return 2;
    s.e = B;
    if (s.e != 9) return 3;
    struct T t = { D, { 10, 20 } };
    if (t.g != 3 || t.a[1] != 20) return 4;
    enum E arr[] = { A, B };
    if (sizeof(arr) != 8 || arr[0] != 4 || arr[1] != 9) return 5;
    enum E scalar = { A };
    if (scalar != 4) return 6;
    return 0;
}
