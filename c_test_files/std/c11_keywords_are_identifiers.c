// std: c11
// C23's new keyword spellings are ordinary identifiers in C11, `typeof`
// included; the reserved `_Bool`-style spellings stay keywords.
int main(void) {
    int bool = 1, true = 2, false = 3, nullptr = 4, static_assert = 5;
    int alignas = 6, alignof = 7, thread_local = 8, constexpr = 9;
    int typeof = 10, typeof_unqual = 11;
    _Bool b = 1;
    _Static_assert(_Alignof(int) == 4, "int alignment");
    return bool + true + false + nullptr + static_assert + alignas + alignof + thread_local +
           constexpr + typeof + typeof_unqual + b + (int)_Alignof(long);
}
