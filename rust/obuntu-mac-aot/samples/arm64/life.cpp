typedef unsigned long size_t; typedef unsigned long long u64;
extern "C" {int printf(const char*,...);int pthread_create(void**,const void*,void*(*)(void*),void*);int pthread_join(void*,void**);void qsort(void*,size_t,size_t,int(*)(const void*,const void*));void*bsearch(const void*,const void*,size_t,size_t,int(*)(const void*,const void*));int atexit(void(*)());int setjmp(long long*);void longjmp(long long*,int);int raise(int);void*malloc(size_t);int pthread_key_create(unsigned long*,void(*)(void*));int pthread_setspecific(unsigned long,const void*);int fflush(void*);
struct sa{void(*h)(int,void*,void*);unsigned m;int f;};int sigaction(int,const sa*,sa*);int mprotect(void*,size_t,int);void*mmap(void*,size_t,int,int,int,long long);void abort();}
static int cmp(const void*a,const void*b){return *(const int*)a-*(const int*)b;}
static void*thr(void*p){int*q=(int*)p;int v[5]={5,3,9,1,*q};qsort(v,5,4,cmp);*q=v[0]*1000+v[4];return p;}
struct Base{virtual ~Base(){} int k; Base(int k):k(k){}}; struct Derived:Base{Derived(int k):Base(k){}}; struct Other{double d;};
static int order[16],n; struct Guard{int i;Guard(int i):i(i){} ~Guard(){order[n++]=i;}};
__attribute__((noinline)) void deep(int d,int kind){Guard g(d);volatile double keep=d*1.5; if(d==0){if(kind==0)throw Derived(42);if(kind==1)throw 7;if(kind==2)throw Other{2.5};if(kind==3)throw "text";}deep(d-1,kind);if(keep!=d*1.5)abort();}
static int viaqsort(const void*a,const void*b){if(*(const int*)a==3||*(const int*)b==3)throw Derived(3);return cmp(a,b);}
static void bye(){printf("atexit ran\n");} struct S{~S(){printf("static destructor ran\n");}} s;
static long long jb[40]; __attribute__((noinline)) static void jumper(int d){if(d==0)longjmp(jb,5);jumper(d-1);printf("no\n");}
static int hits; static void h(int sig,void*info,void*uc){hits=sig*100+(info!=0)+(uc!=0);}
static char*page; static u64 faultpc; static void bus(int sig,void*info,void*uc){hits=sig;u64 a=*(u64*)((char*)info+24);if((char*)a!=page+8)abort();mprotect(page,16384,3);}
static void keyd(void*p){*(int*)p=77;} static unsigned long key; static void*kt(void*p){pthread_setspecific(key,p);return 0;}
extern "C" int main(){
 int v[6]={6,2,9,-4,3,0};qsort(v,6,4,cmp);int w=9;int*f=(int*)bsearch(&w,v,6,4,cmp);printf("sort %d %d %d at %d\n",v[0],v[1],v[5],(int)(f-v));
 void*t[4];int a[4]={10,2,30,-7};for(int i=0;i<4;i++)pthread_create(&t[i],0,thr,&a[i]);for(int i=0;i<4;i++)pthread_join(t[i],0);printf("threads %d %d %d %d\n",a[0],a[1],a[2],a[3]);
 for(int k=0;k<4;k++){n=0;volatile double x19=3.25;int c=k*11;try{deep(5,k);}catch(Base&b){printf("base %d ",b.k);}catch(int i){printf("int %d ",i);}catch(Other&o){printf("other %d ",(int)(o.d*10));}catch(...){printf("any ");}printf("guards %d first %d last %d keep %d %d\n",n,order[0],order[n-1],c,(int)(x19*4));}
 try{try{throw 1;}catch(int){try{throw 2;}catch(int i){printf("inner %d ",i);}throw;}}catch(int i){printf("again %d\n",i);}
 int r=setjmp(jb);if(r==0)jumper(6);printf("longjmp gave %d\n",r);
 sa act={h,0,0x40};sigaction(30,&act,0);raise(30);printf("signal %d\n",hits);
 page=(char*)mmap(0,16384,1,0x1002,-1,0);sa b={bus,0,0x40};sigaction(10,&b,0);page[8]=5;printf("bus %d value %d\n",hits,page[8]);
 int kv=1;pthread_key_create(&key,keyd);void*tt;pthread_create(&tt,0,kt,&kv);pthread_join(tt,0);printf("key destructor %d\n",kv);
 int u[6]={6,2,9,-4,3,0};try{qsort(u,6,4,viaqsort);}catch(Derived&d){printf("thrown through qsort %d\n",d.k);}
 atexit(bye);return 0;}
