typedef int T;

int param_shadow(int T) { return T; }

int proto(int T);
int proto(int x) { return x; }

int main(void) {
    // `T T` declares an ordinary `T` of type `T`; from its initializer on,
    // the name is the variable in this scope
    T T = 5;
    if (T != 5) return 1;
    if (sizeof(T) != 4) return 2;
    T = 6;
    {
        // an ordinary `T` shadows the typedef inside the block
        int T = 2;
        if (T != 2) return 3;
    }
    {
        // ...and a typedef shadows an ordinary outer `T`
        typedef long T;
        T x = sizeof(T);
        if (x != 8) return 4;
    }
    // both inner scopes are gone: `T` is still the variable
    if (T != 6) return 5;
    // a parameter named `T` shadows the typedef in the body, not past it
    if (param_shadow(7) != 7) return 6;
    // a prototype parameter's scope ends at the declarator
    if (proto(8) != 8) return 7;
    // `sizeof (T)` names the type where a type is expected and the
    // variable where an expression is — here the variable, size 4 either way
    if (sizeof(T) != sizeof(int)) return 8;
    // a typedef declared in a `for` init is visible through the loop
    int sum = 0;
    for (typedef int U; sum < 3;) {
        U one = 1;
        sum += one;
    }
    if (sum != 3) return 9;
    // labels live in their own namespace, even beside a typedef name —
    // with or without a leading attribute
    goto T;
    return 10;
[[maybe_unused]] T:
    return T;
}
