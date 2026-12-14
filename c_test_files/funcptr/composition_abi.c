/* Calls through pointers that exhaust the argument registers (nine
   doubles, seven ints, and a float: the overflow is passed on the stack),
   parameters of typedef'd function type (adjusted to pointers), a function
   declared through a function typedef, and structures holding function
   pointers passed and returned by value, including through designated
   brace initializers. The result is a bitmask of failed checks. */
typedef int F(int);
typedef double D10(double, double, double, double, double, double, double, double, double, int, int, int, int, int, int, int, float);
struct pair { float a; int b; };
struct holder { struct pair (*make)(float, int); F *g; };
F neg;
int neg(int x) { return -x; }
int apply(F g, int x) { return g(x); }
double many(double a, double b, double c, double d, double e, double f, double g, double h, double i,
            int j, int k, int l, int m, int n, int o, int p, float q) {
    return a + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7 + h * 8 + i * 9
         + j * 10 + k * 11 + l * 12 + m * 13 + n * 14 + o * 15 + p * 16 + q * 17;
}
struct pair mkpair(float a, int b) { struct pair r = {a, b}; return r; }
struct holder pass(struct holder h) { return h; }
int main(void) {
    int fails = 0;
    D10 *d = many;
    if (d(1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1.0f) != 153) fails |= 1;
    if (apply(neg, 3) != -3 || apply(&neg, -4) != 4) fails |= 2;
    struct holder h = {.g = neg, .make = mkpair};
    struct holder h2 = pass(h);
    struct pair pr = h2.make(1.5f, 9);
    if (pr.a != 1.5f || pr.b != 9 || h2.g(2) != -2 || pass(h).g != neg) fails |= 4;
    struct holder arr[2] = {{mkpair, neg}, [1].g = 0};
    if (arr[0].g(5) != -5 || arr[1].g || arr[1].make) fails |= 8;
    return fails;
}
