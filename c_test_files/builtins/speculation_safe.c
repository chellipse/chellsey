// std: gnu17

#if !__has_builtin(__builtin_speculation_safe_value) || !defined(__HAVE_SPECULATION_SAFE_VALUE)
#error missing speculation-safe value builtin
#endif

static int calls;

static int evaluate(int x) {
    ++calls;
    return x;
}

int main(void) {
    int x = 7, y = 11;
    int *p = __builtin_speculation_safe_value(&x, &y);
    int value = __builtin_speculation_safe_value(evaluate(x), evaluate(y));
    unsigned char c = __builtin_speculation_safe_value((unsigned char)255);
    return p != &x || *p != 7 || value != x || calls != 2 || c != 255;
}
