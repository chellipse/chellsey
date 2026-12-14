// std: c17
// Old-style (K&R) definitions: parameters arrive promoted (char as int,
// float as double) and convert to their declared types on entry; divided
// declarations and array parameters adjust as in a prototype. A preceding
// `()` declaration and a following prototype are both compatible.
int pre();
int chr(a) char a; { return a; }
int uch(a) unsigned char a; { return a; }
int sho(a) short a; { return a; }
int flo(a) float a; { return (int)(a * 2); }
int lng(a) long a; { return (int)a; }
int pre(a) signed char a; { return a; }
int lst(a, b) int a, *b; { return a + *b; }
int arr(a) int a[]; { return a[1]; }
int reg(a) register int a; { a = a + 1; return a; }
int kon(a) const int a; { return a; }
typedef int T;
int tp(a) T a; { return a * 3; }
struct S { int a; int b; };
struct S gs(a) struct S a; { return a; }
enum E { EA, EB = 41 };
int ef(a) enum E a; { return (int)a; }
long double ld(a) long double a; { return a; }
int main(void) {
    int v[3];
    int x = 5;
    struct S s;
    v[0] = 10;
    v[1] = 20;
    v[2] = 30;
    s.a = 20;
    s.b = 22;
    if (chr(65) != 65) return 1;
    if (chr(-1) != -1) return 2;
    if (uch(300) != 44) return 3;
    if (sho(70000) != 4464) return 4;
    if (flo(2.5f) != 5) return 5;
    if (lng(123456) != 123456) return 6;
    if (pre((199, -5)) != -5) return 7;
    if (lst(1, &x) != 6) return 8;
    if (arr(v) != 20) return 9;
    if (reg(1) != 2) return 10;
    if (kon(4) != 4) return 11;
    if (tp(2) != 6) return 12;
    if (gs(s).a != 20 || gs(s).b != 22) return 13;
    if (ef(EB) != 41) return 14;
    if ((int)ld(2.5L) != 2) return 15;
    return 0;
}
