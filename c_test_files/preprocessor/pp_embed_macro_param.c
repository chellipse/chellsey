/* `#embed` parameter clauses supplied through macros are expanded whether or
   not the resource name is a literal header name (N3220 6.10.4.1p6). */
#define IE if_empty(42)
#define F "/dev/null"
#define CLAUSES limit(1) prefix(10 + ) suffix( + 3)
int main(void) {
    int a =
#embed "/dev/null" IE
    ;
    int b =
#embed F IE
    ;
    int c =
#embed "byte.bin" CLAUSES
    ;
    return (a + b + c) & 255;
}
