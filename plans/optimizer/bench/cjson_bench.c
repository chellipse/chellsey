#include "cJSON.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int main(int argc,char**argv){
 int iters = argc>1?atoi(argv[1]):20;
 const char *path = argc>2?argv[2]:".probe/bench/big.json";
 FILE *f=fopen(path,"rb"); if(!f){perror("open");return 1;}
 fseek(f,0,SEEK_END); long n=ftell(f); fseek(f,0,SEEK_SET);
 char *buf=malloc(n+1); if(fread(buf,1,n,f)!=(size_t)n)return 1; buf[n]=0; fclose(f);
 long total=0;
 for(int i=0;i<iters;i++){
   cJSON *j=cJSON_Parse(buf); if(!j){fprintf(stderr,"parse fail\n");return 1;}
   char *out=cJSON_PrintUnformatted(j); if(!out)return 1;
   total += (long)strlen(out);
   cJSON_Delete(j); free(out);
 }
 printf("iters=%d bytes=%ld total=%ld\n",iters,n,total);
 return 0;
}
