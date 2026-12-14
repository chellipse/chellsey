// error: invalid use of structure with flexible array member
struct S { int n; char data[]; };
int main(void) { struct S a[2]; return (int)sizeof(a); }
// ---
// error: invalid use of structure with flexible array member
struct Inner { int n; char data[]; };
struct Outer { struct Inner in; int x; };
int main(void) { struct Outer o; return (int)sizeof(o); }
// ---
// error: invalid use of structure with flexible array member
typedef struct { int n; char data[]; } T;
int main(void) { T a[2]; return (int)sizeof(a); }
