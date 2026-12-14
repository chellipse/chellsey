[[nodiscard]] int answer(void) { return 42; }
[[__nodiscard__]] int seven(void) { return 7; }
[[deprecated("use seven")]] int old(void) { return 7; }
[[noreturn]] void unreachable(void);
[[unsequenced]] int three(void);
[[reproducible]] int three_impl(void) { return 3; }
int three(void) { return three_impl(); }

[[maybe_unused]] int helper(int [[maybe_unused]] unused_param) { return 1; }

int fwd(void) [[nodiscard]];
int fwd(void) { return 5; }

int main(void)
{
    [[maybe_unused]] int a = 0;
    int b [[maybe_unused]] = 0;
    int c [[maybe_unused]];
    int arr[3] [[maybe_unused]];
    int v = 9;
    int * [[maybe_unused]] p = &v;
    arr[0] = 4;
    [[maybe_unused]] int d = a + b + arr[0] + *p;

    int total = answer() + seven() + old() + three() + fwd() + helper(0);
    switch (total) {
    case 65:
        [[fallthrough]];
    default:
        break;
    }
    [[gnu::used]] if (total == 65) {
        return 0;
    }
    return 1;
}
