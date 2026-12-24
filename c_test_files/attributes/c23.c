[[nodiscard]] int answer(void) { return 42; }
[[__nodiscard__]] int seven(void) { return 7; }
[[nodiscard("check me")]] int nd_msg(void) { return 2; }
[[__nodiscard__("reason")]] int nd_msg2(void) { return 3; }
[[deprecated("use seven")]] int old(void) { return 7; }
[[noreturn]] void unreachable_fn(void);
[[_Noreturn]] void unreachable_kw(void);
[[___Noreturn__]] void unreachable_dunder(void);
[[unsequenced]] int three(void);
[[reproducible]] int three_impl(void) { return 3; }
int three(void) { return three_impl(); }

struct [[nodiscard("use struct")]] NdStruct { int x; };
enum [[nodiscard("use enum")]] NdEnum { ND_ONE = 1 };

#if __has_c_attribute(_Noreturn) != 202311L || __has_c_attribute(___Noreturn__) != 202311L
#error "__has_c_attribute(_Noreturn) must be 202311L"
#endif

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

    struct NdStruct ns = { ND_ONE };
    int total = answer() + seven() + old() + three() + fwd() + helper(0)
                + nd_msg() + nd_msg2() + ns.x;
    switch (total) {
    case 71:
        [[fallthrough]];
    default:
        break;
    }
    [[gnu::used]] if (total == 71) {
        return 0;
    }
    return 1;
}
