// error: integer overflow in constant expression of type `int`
int main(void) { switch (0) { case 2147483647 + 1: break; } return 0; }
// ---
// error: division by zero
int main(void) { switch (0) { case 1 / 0: break; } return 0; }
// ---
// error: shift count `32` is out of range for `int`
int main(void) { switch (0) { case 1 << 32: break; } return 0; }
// ---
// error: left shift of negative value `-1`
int main(void) { switch (0) { case -1 << 1: break; } return 0; }
// ---
// error: integer overflow in constant expression of type `int`
int main(void) { switch (0) { case (-2147483647 - 1) % -1: break; } return 0; }
// ---
// error: duplicate case value `0`
int main(void) {
    switch (0) {
        case 4294967296L: break;
        case 0: break;
    }
    return 0;
}
// ---
// error: case label is not an integer constant expression
int main(void) {
    int x = 0;
    switch (0) { case 0 && x: break; }
    return 0;
}
// ---
// error: integer overflow in constant expression of type `long`
int main(void) { switch (0) { case -(-9223372036854775807L - 1): break; } return 0; }
// ---
// error: duplicate case value `1`
int main(void) { switch (0) { case 1: case 1: break; } return 0; }
// ---
// error: multiple `default` labels in one switch
int main(void) { switch (0) { default: default: break; } return 0; }
// ---
// error: `case` label not within a switch
int main(void) { case 1: return 0; }
// ---
// error: switch quantity is not an integer
int main(void) { int *p = 0; switch (p) { default: break; } return 0; }
