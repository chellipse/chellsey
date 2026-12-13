/* Valid C23 hex constant with digit separator after `e`/`E` fails because
   dfa_pp_number has no `'` transition out of St::SignLetter. */
int main(void) { return 0xbe'ef & 255; }
