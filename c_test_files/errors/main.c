// error: return type of `main` is not `int`
void main(void) {}
// ---
// error: return type of `main` is not `int`
long main(void) { return 0; }
// ---
// error: return type of `main` is not `int`
char main(void) { return 0; }
// ---
// error: return type of `main` is not `int`
unsigned main(void) { return 0; }
// ---
// error: return type of `main` is not `int`
_Bool main(void) { return 1; }
// ---
// error: return type of `main` is not `int`
int *main(void) { return 0; }
// ---
// error: `main` takes only zero, two, or three arguments
int main(int argc) { return argc; }
// ---
// error: `main` takes only zero, two, or three arguments
int main(int argc, char **argv, char **envp, char **extra) { return 0; }
// ---
// error: first argument of `main` should be `int`
int main(char **argv) { return 0; }
// ---
// error: first argument of `main` should be `int`
int main(long argc) { return 0; }
// ---
// error: first argument of `main` should be `int`
int main(int *argc) { return 0; }
// ---
// error: first argument of `main` should be `int`
int main(char *argv) { return 0; }
// ---
// error: first argument of `main` should be `int`
int main(void *p) { return 0; }
// ---
// error: second argument of `main` should be `char **`
int main(int argc, long argv) { return 0; }
// ---
// error: return type of `main` is not `int`
void main(int argc) {}
// ---
// error: third argument of `main` should be `char **`
int main(int argc, char **argv, long **envp) { return 0; }
