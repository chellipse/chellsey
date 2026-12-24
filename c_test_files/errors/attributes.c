// error: expected string literal in `nodiscard` attribute
[[nodiscard(1)]] int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: expected string literal in `nodiscard` attribute
[[nodiscard("a", "b")]] int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: `_Noreturn` attribute does not take any arguments
[[_Noreturn(1)]] void f(void);
int main(void) { return 0; }
// ---
// error: `_Noreturn` attribute does not take any arguments
[[___Noreturn__(1)]] void f(void);
int main(void) { return 0; }
// ---
// error: `maybe_unused` attribute does not take any arguments
int main(void) { [[maybe_unused(1)]] int x = 0; return x; }
// ---
// error: parentheses must be omitted if attribute argument list is empty
[[nodiscard()]] int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: expected string literal in `deprecated` attribute
[[deprecated(1)]] int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: expected string literal in `deprecated` attribute
[[deprecated("a", "b")]] int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: `fallthrough` attribute does not take any arguments
int main(void) {
    switch (0) {
    case 0:
        [[fallthrough(1)]];
    default:
        return 0;
    }
}
// ---
// error: deprecated message is not a string
__attribute__((deprecated(1))) int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: attributes should be specified before the declarator in a function definition
int f(void) __attribute__((noinline)) { return 0; }
int main(void) { return f(); }
// ---
// error: expected an attribute name
[[a::b::c]] int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: requested alignment 3 is not a power of two
__attribute__((aligned(3))) int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: section attribute cannot be specified for local variables
int main(void) {
    int x __attribute__((section(".probe"))) = 0;
    return x;
}
// ---
// error: `section` attribute requires a string literal
int x __attribute__((section(1)));
int main(void) { return x; }
// ---
// error: weak declaration of `sx` must be public
static __attribute__((weak)) int sx = 1;
int main(void) { return sx; }
// ---
// error: weak declaration of `f` must be public
__attribute__((weak)) static int f(void) { return 1; }
int main(void) { return f(); }
// ---
// error: constructor priorities must be integers from 0 to 65535 inclusive
__attribute__((constructor(-1))) void f(void) {}
int main(void) { return 0; }
// ---
// error: destructor priorities must be integers from 0 to 65535 inclusive
__attribute__((destructor(65536))) void f(void) {}
int main(void) { return 0; }
// ---
// error: unknown machine mode `BOGUS`
typedef int A __attribute__((mode(BOGUS)));
int main(void) { A x = 1; return (int)sizeof(x); }
// ---
// error: wrong number of arguments specified for `mode` attribute
typedef int A __attribute__((mode()));
int main(void) { A x = 1; return (int)sizeof(x); }
// ---
// error: mode `SI` applied to inappropriate type
typedef float F __attribute__((mode(SI)));
int main(void) { F x = 1; return (int)sizeof(x); }
// ---
// error: mode `QI` applied to inappropriate type
typedef _Bool B __attribute__((mode(QI)));
int main(void) { B x = 1; return (int)sizeof(x); }
// ---
// error: mode `QI` applied to inappropriate type
__attribute__((mode(QI))) int f(void) { return 1; }
int main(void) { return f(); }
// ---
// error: invalid pointer mode `QI`
int *p __attribute__((mode(QI)));
int main(void) { return p != 0; }
// ---
// error: mode `QI` applied to inappropriate type
__attribute__((mode(QI))) int arr[3];
int main(void) { return (int)sizeof(arr); }
// ---
// error: requested alignment 3 is not a power of two
int x __attribute__((aligned(3)));
int main(void) { return x; }
// ---
// error: requested alignment is negative
int x __attribute__((aligned(-4)));
int main(void) { return x; }
// ---
// error: requested alignment is not an integer constant
int n = 16;
int x __attribute__((aligned(n)));
int main(void) { return x; }
// ---
// error: alignment of array elements is greater than element size
typedef int over_int __attribute__((aligned(16)));
over_int arr[2];
int main(void) { return arr[0]; }
// ---
// error: parentheses must be omitted if attribute argument list is empty
[[gnu::aligned()]] int x;
int main(void) { return x; }
// ---
// error: attribute `visibility` argument must be one of
int x __attribute__((visibility("bogus"))) = 1;
int main(void) { return x; }
// ---
// error: visibility argument not a string
int x __attribute__((visibility(1))) = 1;
int main(void) { return x; }
// ---
// error: wrong number of arguments specified for `visibility` attribute
int x __attribute__((visibility())) = 1;
int main(void) { return x; }
// ---
// error: redeclared with different visibility
int x __attribute__((visibility("hidden"), visibility("default"))) = 1;
int main(void) { return x; }
// ---
// error: `alias` attribute requires a string literal
extern int x __attribute__((alias(1)));
int main(void) { return 0; }
// ---
// error: wrong number of arguments specified for `cleanup` attribute
int main(void) { int x __attribute__((cleanup())) = 1; return x; }
// ---
// error: wrong number of arguments specified for `cleanup` attribute
int main(void) { int x __attribute__((cleanup)) = 1; return x; }
// ---
// error: cleanup argument not an identifier
void f(int *p);
int main(void) { int x __attribute__((cleanup("f"))) = 1; return x; }
// ---
// error: cleanup argument not a function
int main(void) { int x __attribute__((cleanup(missing))) = 1; return x; }
// ---
// error: cleanup argument not a function
int not_a_func;
int main(void) { int x __attribute__((cleanup(not_a_func))) = 1; return x; }
// ---
// error: cleanup argument not a function
void (*fp)(int *);
int main(void) { int x __attribute__((cleanup(fp))) = 1; return x; }
// ---
// error: cleanup argument not a function
void f(int *p);
int main(void) { int f = 1; int x __attribute__((cleanup(f))) = f; return x; }
// ---
// error: address of register variable `x` requested
void f(int *p);
int main(void) { register int x __attribute__((cleanup(f))) = 1; return x; }
// ---
// error: `f` takes 0 argument(s), but 1 given
void f(void);
int main(void) { int x __attribute__((cleanup(f))) = 1; return x; }
// ---
// error: `f` takes 2 argument(s), but 1 given
void f(int *p, int y);
int main(void) { int x __attribute__((cleanup(f))) = 1; return x; }
// ---
// error: incompatible types assigning `int *` to `double *`
void f(double *p);
int main(void) { int x __attribute__((cleanup(f))) = 1; return x; }
// ---
// error: incompatible types assigning `int (*)[3]` to `int *`
void f(int *p);
int main(void) { int a[3] __attribute__((cleanup(f))) = {1, 2, 3}; return a[0]; }
// ---
// error: wrong number of arguments specified for `target` attribute
__attribute__((target)) int f(void) { return 1; }
int main(void) { return f(); }
// ---
// error: wrong number of arguments specified for `target` attribute
__attribute__((target())) int f(void) { return 1; }
int main(void) { return f(); }
// ---
// error: attribute `target` argument is not a string
__attribute__((target(1))) int f(void) { return 1; }
int main(void) { return f(); }
// ---
// error: wrong number of arguments specified for `optimize` attribute
__attribute__((optimize)) int f(void) { return 1; }
int main(void) { return f(); }
// ---
// error: wrong number of arguments specified for `optimize` attribute
__attribute__((optimize())) int f(void) { return 1; }
int main(void) { return f(); }
