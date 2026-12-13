/* A function's type at each point is the composite of its declarations so
   far (6.2.7p4). `first` is defined with an unknown-length return type after
   a prototype that knows it; `second` is called through an unknown-length
   prototype before its definition completes the parameter type. Either way
   the value crosses unchanged: compatible types share a representation. */
int (*first(int (*p)[3]))[3];
int (*first(int (*p)[3]))[] { return p; }

int second(int (*p)[]);

int main(void) {
    int a[3];
    a[0] = 7;
    a[2] = 5;
    return (*first(&a))[0] * second(&a);
}

int second(int (*p)[3]) { return (*p)[2]; }
