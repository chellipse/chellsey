/* The classic examples of N3220 6.10.5.6, made observable: a
   self-referential function-like macro whose name is painted blue and
   therefore still calls the real function f, nested a*g / a*g(a)
   rescanning, and an object-like macro expanding to a parenthesised
   expression used inside the self-referential expansion. */
int f(int a) { return a + 1; }

#define x (3)
#define f(a) f(x * (a))
#define g(a) a*g
#define h(a) a*g(a)

int main(void) {
    int g = 10;
    int r = 0;
    r += f(2);    /* f((3) * (2)) -> real f(6) = 7 */
    r += g(2);    /* 2*g = 20 */
    r += h(5) & 255; /* 5*g(5) -> 5*5*g = 250, masked to fit */
    return r;     /* 7 + 20 + 250 = 277 -> wraps to 21 */
}
