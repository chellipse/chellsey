// std: gnu17
// `deprecated` on functions, variables, typedefs, and enumerators:
// uses warn (see tests/driver.rs), declarations do not, and the
// program behaves as if the attributes were absent.
__attribute__((deprecated)) static int oldfn(void) { return 1; }
__attribute__((deprecated("use newvar instead"))) static int oldvar = 2;
typedef __attribute__((deprecated)) int OldInt;
enum E { EA __attribute__((deprecated)), EB = 4 };

int main(void) {
    OldInt x = oldfn() + oldvar + EA + EB;
    return x == 7 ? 0 : 1;
}
