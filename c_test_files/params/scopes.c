/* A parameter shares the function body's outermost scope (6.2.1p4), so only
   a nested block may redeclare its name; each prototype has a scope of its
   own, so separate declarators reuse names freely. */
int f(int x);
int g(int x);

int f(int x) {
    {
        int x = 3;
        if (x != 3) return 1;
    }
    return x;
}

int g(int x) { return x + 1; }

int main(void) { return f(2) + g(3) - 6; }
