// std: gnu11
// GNU C11 has C11's keyword set plus `typeof`; `typeof_unqual` and the rest
// of C23's new spellings are ordinary identifiers.
int main(void) {
    int bool = 1, true = 2, false = 3, nullptr = 4, static_assert = 5;
    int alignas = 6, alignof = 7, thread_local = 8, constexpr = 9;
    int typeof_unqual = 11;
    return bool + true + false + nullptr + static_assert + alignas + alignof + thread_local +
           constexpr + typeof_unqual;
}
