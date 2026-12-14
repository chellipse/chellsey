// error: void value not ignored as it ought to be
int main(void) { int x = ({ }); return x; }
// ---
// error: void value not ignored as it ought to be
int main(void) { int x = ({ int y = 1; }); return x; }
// ---
// error: void value not ignored as it ought to be
int main(void) { int x = ({ if (1) 2; }); return x; }
// ---
// error: void value not ignored as it ought to be
int main(void) { int x = ({ 1; {} }); return x; }
// ---
// error: void value not ignored as it ought to be
int main(void) { int x = ({ 1; lbl:; }); return x; }
// ---
// error: jump into statement expression
int main(void) { goto inside; ({ inside: 1; }); return 0; }
// ---
// error: jump into statement expression
int main(void) { ({ goto b; }); ({ b: 1; }); return 0; }
// ---
// error: jump into statement expression
int main(void) { return ({ goto inner; ({ inner: 1; }); }); }
// ---
// error: `case` label not within a switch
int main(void) {
    switch (1) {
        int x = ({ case 1: 5; });
        return x;
    }
    return 0;
}
// ---
// error: `default` label not within a switch
int main(void) {
    switch (1) {
        int x = ({ default: 5; });
        return x;
    }
    return 0;
}
// ---
// error: statement expression is not allowed outside a function
_Static_assert(({ 1; }), "nope");
int main(void) { return 0; }
// ---
// error: case label is not an integer constant expression
int main(void) {
    switch (1) {
    case ({ 1; }): return 0;
    }
    return 1;
}
// ---
// error: use of undeclared identifier `y`
int main(void) { ({ int y = 1; y; }); return y; }
