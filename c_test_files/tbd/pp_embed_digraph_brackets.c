/* #embed balanced-token scanning does not treat digraphs `<:`, `:>`, `<%`, `%>`
   as brackets (N3220 6.4.6p3, 6.10.4.1p1). gcc returns 7; chellsey rejects
   `a[0:>` as an unbalanced embed parameter. */
int main(void) {
    int a[2];
    a[0] = 7;
    int x =
#embed "/dev/null" if_empty(a[0:>)
    ;
    return x;
}
