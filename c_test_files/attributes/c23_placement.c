// flags: -std=c23

[[nodiscard]] int a = 1;
[[noreturn]] int b = 2;
[[fallthrough]] int c = 3;

struct [[nodiscard]] S { int member; };
enum [[nodiscard]] E { VALUE = 4 };

int main(void) {
    auto s = (struct S){VALUE};
    switch (s.member) {
    case VALUE: {
        a += b;
        [[fallthrough]];
    }
    case 0:
        c += a;
        [[fallthrough]];
    }
    return c != 6;
}
