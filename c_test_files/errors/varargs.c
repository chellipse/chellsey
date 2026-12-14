// error: expected ')'
int f(int, ..., int);
int main(void) { return 0; }
// ---
// error: takes at least 1 argument(s), but 0 given
int f(int n, ...);
int main(void) { return f(); }
// ---
// error: conflicting declaration of `f`
int f(int);
int f(int, ...);
int main(void) { return 0; }
// ---
// error: conflicting declaration of `f`
int f(...);
int f(int);
int main(void) { return 0; }
// ---
// error: void value not ignored as it ought to be
void g(void);
int f(int n, ...);
int main(void) { return f(1, g()); }
// ---
// error: incompatible types assigning
int f(int *p, ...);
int main(void) { return f(1.0, 2); }
// ---
// error: argument to `__builtin_va_arg` has type `int`, not `va_list`
int f(int n, ...) {
    int x = 0;
    return __builtin_va_arg(x, int) + n;
}
int main(void) { return f(0); }
// ---
// error: argument to `__builtin_va_start` has type `int *`, not `va_list`
int f(int n, ...) {
    int x[1];
    __builtin_va_start(x, n);
    return n;
}
int main(void) { return f(0); }
// ---
// error: `__builtin_va_copy` takes 2 argument(s), but 1 given
int f(int n, ...) {
    __builtin_va_list ap;
    __builtin_va_start(ap, n);
    __builtin_va_copy(ap);
    return n;
}
int main(void) { return f(0); }
// ---
// error: is not assignable
int f(int n, ...) {
    __builtin_va_list ap, aq;
    __builtin_va_start(ap, n);
    aq = ap;
    __builtin_va_end(ap);
    return n;
}
int main(void) { return f(0); }
// ---
// error: void value not ignored as it ought to be
int f(int n, ...) {
    __builtin_va_list ap;
    int r = __builtin_va_start(ap, n);
    return r;
}
int main(void) { return f(0); }
// ---
// tbd: `va_arg` of `char`, which is promoted when passed through `...`, is not yet supported (TBD)
int f(int n, ...) {
    __builtin_va_list ap;
    __builtin_va_start(ap, n);
    char c = n ? __builtin_va_arg(ap, char) : 0;
    __builtin_va_end(ap);
    return c;
}
int main(void) { return f(0); }
// ---
// tbd: `va_arg` of `float`, which is promoted when passed through `...`, is not yet supported (TBD)
int f(int n, ...) {
    __builtin_va_list ap;
    __builtin_va_start(ap, n);
    float x = n ? __builtin_va_arg(ap, float) : 0;
    __builtin_va_end(ap);
    return x;
}
int main(void) { return f(0); }
// ---
// tbd: designating a `__va_list_tag` object is not yet supported (TBD)
int f(int n, ...) {
    __builtin_va_list ap;
    void *p = &ap[0];
    return p != 0 && n;
}
int main(void) { return f(0); }
// ---
// error: `va_arg` of incomplete type `struct s`
struct s;
int f(int n, ...) {
    __builtin_va_list ap;
    __builtin_va_start(ap, n);
    __builtin_va_arg(ap, struct s);
    __builtin_va_end(ap);
    return n;
}
int main(void) { return f(0); }
