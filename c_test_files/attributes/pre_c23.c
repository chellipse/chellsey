// std: c11
[[nodiscard]] int f(void) { return 0; }
__attribute__((noinline)) int g(void) { return 0; }
int main(void) { [[maybe_unused]] int x = f() + g(); return x; }
