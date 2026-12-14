typedef int T;
typedef int F(void);
typedef int G(int);
typedef F AliasVoid;
typedef T *TP;

// `F f;` declares a function; the definition may come later
F answer;
int answer(void) { return 42; }

G inc;
int inc(int x) { return x + 1; }

// a function type's own alias used the same way
AliasVoid alias_answer;
int alias_answer(void) { return 40; }

// parameters and returns spelled through typedefs, named and abstract
TP identity(TP p) { return p; }
int first(T);
int first(T x) { return x; }

static_assert(sizeof(T) == 4);
int main(void) {
    if (answer() != 42) return 1;
    if (inc(41) != 42) return 2;
    if (alias_answer() != 40) return 3;
    T x = 9;
    if (*identity(&x) != 9) return 4;
    if (first(5) != 5) return 5;
    // a block-scope declaration through the function typedef
    F answer;
    if (answer() + inc(0) != 43) return 6;
    return 0;
}
