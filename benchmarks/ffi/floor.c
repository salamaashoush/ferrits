#include <dlfcn.h>
#include <stdio.h>
#include <time.h>
// The same loop the TypeScript beside this runs, so the two columns differ in
// the language and in nothing else: the warmup is here too, and the numbers
// printed are the same two names the runner reads.
int main(int argc,char**argv){
  (void)argc;
  void*h=dlopen(argv[1],RTLD_NOW); int(*addi)(int,int)=dlsym(h,"addi");
  const long N=100000000; struct timespec a,b; long s=0;
  for(int w=0;w<3;w++){long warm=0; for(long i=0;i<1000000;i++) warm+=addi((int)i,1); (void)warm;}
  clock_gettime(CLOCK_MONOTONIC,&a);
  for(long i=0;i<N;i++) s+=addi((int)i,1);
  clock_gettime(CLOCK_MONOTONIC,&b);
  double ms=(b.tv_sec-a.tv_sec)*1e3+(b.tv_nsec-a.tv_nsec)/1e6;
  printf("ffi_addi:%.0f\ncheck:%ld\n", ms, s);
  return 0;}
