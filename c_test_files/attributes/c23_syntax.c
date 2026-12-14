[[]] int a(void) { return 1; }
[[,,]] int b(void) { return 2; }
<:<:nodiscard:>:> int c(void) { return 3; }
[ [nodiscard] ] int d(void) { return 4; }
[[vendor::frobnicate(1, "x", y(z))]] int e(void) { return 5; }
[[frobnicate]] int f(void) { return 6; }
[[nodiscard,]] int g(void) { return 7; }

int main(void)
{
    [[maybe_unused]];
    int total = a() + b() + c() + d() + e() + f() + g();
    for ([[maybe_unused]] int i = 0; i < 1; i++) {
        total += i;
    }
    if (total == 28) {
        return 0;
    }
    return 1;
}
