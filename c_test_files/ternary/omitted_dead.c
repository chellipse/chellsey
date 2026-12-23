// std: gnu17
int bad(void) __attribute__((error("unreachable fallback")));
void fail(void) __attribute__((error("unreachable fallback")));

int main(void) {
    int a = 1 ?: bad();
    _Complex int b = 2i ?: bad();
    3 ?: fail();
    return a != 1 || b != 2i;
}
