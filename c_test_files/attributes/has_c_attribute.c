#if __has_c_attribute(nodiscard) != 202311L
#error nodiscard value
#endif
#if __has_c_attribute(deprecated) != 202311L
#error deprecated value
#endif
#if __has_c_attribute(fallthrough) != 202311L
#error fallthrough value
#endif
#if __has_c_attribute(maybe_unused) != 202311L
#error maybe_unused value
#endif
#if __has_c_attribute(noreturn) != 202311L
#error noreturn value
#endif
#if __has_c_attribute(_Noreturn) != 202311L
#error _Noreturn value
#endif
#if __has_c_attribute(___Noreturn__) != 202311L
#error underscored _Noreturn value
#endif
#if __has_c_attribute(unsequenced) != 202311L
#error unsequenced value
#endif
#if __has_c_attribute(reproducible) != 202311L
#error reproducible value
#endif
#if __has_c_attribute(__nodiscard__) != 202311L
#error underscored nodiscard value
#endif
#if __has_c_attribute(gnu::unused) != 1
#error gnu unused value
#endif
#if __has_c_attribute(frobnicate) != 0
#error unknown value
#endif
int main(void) { return 0; }
