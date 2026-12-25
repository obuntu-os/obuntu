#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <math.h>
#define N 67
static uint32_t s=12345; static uint32_t rnd(void){s^=s<<13;s^=s>>17;s^=s<<5;return s;}
static uint64_t H; static void h(const void*p,size_t n){const uint8_t*b=p;for(size_t i=0;i<n;i++){H^=b[i];H*=1099511628211ull;}}
#define NI __attribute__((noinline))
#define SHOW(name) do{printf("%-18s %016llx\n",name,(unsigned long long)H);H=14695981039346656037ull;}while(0)
static uint8_t raw[8][N*8+64];
static void fill(int k){for(int i=0;i<8;i++)for(size_t j=0;j<sizeof raw[0];j+=4){uint32_t r=rnd(); if(k==1&&(rnd()&3)==0){static const uint32_t e[]={0,~0u,0x80000000u,0x7fffffff,0x80808080,0x7f7f7f7f,0x80008000,0x7fff7fff,1,0x00010001}; r=e[rnd()%10];} memcpy(raw[i]+j,&r,4);}}
static int64_t clampv(int64_t v,int64_t lo,int64_t hi){return v<lo?lo:v>hi?hi:v;}
#define INTS(T,U,W,UW,LO,HI,UHI,B) \
NI static void bin_##T(T*restrict o,const T*restrict a,const T*restrict b,U*restrict uo,const U*restrict ua,const U*restrict ub,int k,int n){ switch(k){\
case 0:for(int i=0;i<n;i++)o[i]=(T)((U)a[i]+(U)b[i]);break; case 1:for(int i=0;i<n;i++)o[i]=(T)((U)a[i]-(U)b[i]);break;\
case 2:for(int i=0;i<n;i++)o[i]=(T)((UW)a[i]*(UW)b[i]);break; case 3:for(int i=0;i<n;i++)o[i]=a[i]>b[i]?a[i]:b[i];break;\
case 4:for(int i=0;i<n;i++)o[i]=a[i]<b[i]?a[i]:b[i];break; case 5:for(int i=0;i<n;i++)uo[i]=ua[i]>ub[i]?ua[i]:ub[i];break;\
case 6:for(int i=0;i<n;i++)uo[i]=ua[i]<ub[i]?ua[i]:ub[i];break; case 7:for(int i=0;i<n;i++)o[i]=clampv((int64_t)a[i]+b[i],LO,HI);break;\
case 8:for(int i=0;i<n;i++)o[i]=clampv((int64_t)a[i]-b[i],LO,HI);break; case 9:for(int i=0;i<n;i++)uo[i]=(uint64_t)ua[i]+ub[i]>UHI?UHI:ua[i]+ub[i];break;\
case 10:for(int i=0;i<n;i++)uo[i]=ua[i]>ub[i]?ua[i]-ub[i]:0;break; case 11:for(int i=0;i<n;i++)uo[i]=((uint64_t)ua[i]+ub[i]+1)>>1;break;\
case 12:for(int i=0;i<n;i++)o[i]=((int64_t)a[i]+b[i]+1)>>1;break; case 13:for(int i=0;i<n;i++)uo[i]=((uint64_t)ua[i]+ub[i])>>1;break;\
case 14:for(int i=0;i<n;i++)uo[i]=ua[i]>ub[i]?ua[i]-ub[i]:ub[i]-ua[i];break; case 15:for(int i=0;i<n;i++)uo[i]=a[i]>b[i]?(U)a[i]-(U)b[i]:(U)b[i]-(U)a[i];break;\
case 16:for(int i=0;i<n;i++)o[i]=a[i]>>3;break; case 17:for(int i=0;i<n;i++)uo[i]=ua[i]>>3;break; case 18:for(int i=0;i<n;i++)uo[i]=ua[i]<<3;break;\
case 19:for(int i=0;i<n;i++)uo[i]=(ua[i]>>3)|(U)(ua[i]<<(B-3));break; case 20:for(int i=0;i<n;i++)uo[i]=ub[i]<<(ua[i]&(B-1));break;\
case 21:for(int i=0;i<n;i++)o[i]=b[i]>>(ua[i]&(B-1));break; case 22:for(int i=0;i<n;i++)uo[i]=ub[i]>>(ua[i]&(B-1));break;\
case 23:for(int i=0;i<n;i++)o[i]=a[i]==b[i]?a[i]:~b[i];break; case 24:for(int i=0;i<n;i++)uo[i]=ua[i]>=ub[i]?ua[i]^7:ub[i];break;\
case 25:for(int i=0;i<n;i++)o[i]=a[i]<0?(T)-(U)a[i]:a[i];break; case 26:for(int i=0;i<n;i++)uo[i]=(ua[i]&ub[i])?~ua[i]:ub[i]|3;break;\
case 27:for(int i=0;i<n;i++)uo[i]=(ua[i]&~ub[i])|(ub[i]&0x55);break; case 28:for(int i=0;i<n;i++)uo[i]=ua[i]|~ub[i];break;\
case 29:for(int i=0;i<n;i++)o[i]=((int64_t)a[i]+4)>>3;break; case 30:for(int i=0;i<n;i++)uo[i]+=ua[i]>>5;break;\
case 31:for(int i=0;i<n;i++)uo[i]-=(U)((UW)ua[i]*(UW)ub[i]);break; case 32:for(int i=0;i<n;i++)uo[i]=(U)__builtin_popcountll(ua[i]);break;\
case 33:for(int i=0;i<n;i++)uo[i]=ua[i]?__builtin_clzll((uint64_t)ua[i])-(64-B):B;break; case 34:for(int i=0;i<n;i++)o[n-1-i]=a[i];break;\
case 35:for(int i=0;i<n/2;i++){o[2*i]=a[i];o[2*i+1]=b[i];}break; case 36:for(int i=0;i<n/2;i++)o[i]=a[2*i]+b[2*i+1];break;\
case 37:for(int i=0;i<n/4;i++){o[4*i]=a[i];o[4*i+1]=b[i];o[4*i+2]=a[i]^b[i];o[4*i+3]=a[i]&b[i];}break; case 38:for(int i=0;i<n/3;i++)o[i]=a[3*i]+b[3*i+1]-a[3*i+2];break;\
case 39:for(int i=0;i<n/4;i++)o[i]=a[4*i]+b[4*i+1]-a[4*i+2]+a[4*i+3];break;}}\
NI static void wide_##T(W*restrict o,const T*restrict a,const T*restrict b,UW*restrict uo,const U*restrict ua,const U*restrict ub,T*restrict nn,U*restrict un,const W*restrict wa,const UW*restrict uwa,int k,int n){ switch(k){\
case 0:for(int i=0;i<n;i++)o[i]=(W)a[i]+b[i];break; case 1:for(int i=0;i<n;i++)o[i]=(W)a[i]*b[i];break; case 2:for(int i=0;i<n;i++)uo[i]=(UW)ua[i]*ub[i];break;\
case 3:for(int i=0;i<n;i++)uo[i]+=(UW)ua[i]*ub[i];break; case 4:for(int i=0;i<n;i++)o[i]=(W)((UW)o[i]-(UW)((W)a[i]*b[i]));break; case 5:for(int i=0;i<n;i++)uo[i]=(UW)ua[i]<<2;break;\
case 6:for(int i=0;i<n;i++)o[i]=(W)((UW)o[i]+(UW)(W)a[i]);break; case 7:for(int i=0;i<n;i++)uo[i]=(UW)ua[i]-ub[i];break; case 8:for(int i=0;i<n;i++)nn[i]=(T)wa[i];break;\
case 9:for(int i=0;i<n;i++)nn[i]=clampv(wa[i],LO,HI);break; case 10:for(int i=0;i<n;i++)un[i]=clampv(wa[i],0,UHI);break; case 11:for(int i=0;i<n;i++)un[i]=uwa[i]>UHI?UHI:uwa[i];break;\
case 12:for(int i=0;i<n;i++)un[i]=uwa[i]>>5;break; case 13:for(int i=0;i<n;i++)nn[i]=clampv(((__int128)wa[i]+8)>>4,LO,HI);break; case 14:for(int i=0;i<n;i++)un[i]=clampv(((__int128)wa[i]+8)>>4,0,UHI);break;\
case 15:for(int i=0;i<n;i++)un[i]=(uwa[i]+(UW)16)>>5;break; case 16:for(int i=0;i<n;i++)un[i]=(U)((uwa[i]+uo[i])>>B);break; case 17:for(int i=0;i<n;i++)nn[i]=(T)(((W)a[i]*b[i])>>B);break;\
case 18:for(int i=0;i<n;i++)uo[i]+=ua[i]>ub[i]?ua[i]-ub[i]:ub[i]-ua[i];break; case 19:for(int i=0;i<n/2;i++)uo[i]=(UW)ua[2*i]+ua[2*i+1];break; }}\
NI static int64_t red_##T(const T*restrict a,const U*restrict ua,const T*restrict b,int k,int n){int64_t r=0;T m; U um; switch(k){\
case 0:for(int i=0;i<n;i++)r+=a[i];break; case 1:for(int i=0;i<n;i++)r+=ua[i];break; case 2:m=a[0];for(int i=0;i<n;i++)if(a[i]>m)m=a[i];r=m;break; case 3:m=a[0];for(int i=0;i<n;i++)if(a[i]<m)m=a[i];r=m;break;\
case 4:um=ua[0];for(int i=0;i<n;i++)if(ua[i]>um)um=ua[i];r=um;break; case 5:um=ua[0];for(int i=0;i<n;i++)if(ua[i]<um)um=ua[i];r=um;break; case 6:{uint32_t q=0;for(int i=0;i<n;i++)q+=(uint32_t)a[i]*(uint32_t)b[i];r=q;}break;\
case 7:for(int i=0;i<n;i++)r+=a[i]==b[i];break; case 8:{T q=0;for(int i=0;i<n;i++)q^=a[i];r=q;}break; case 9:{U q=0;for(int i=0;i<n;i++)q=(U)(q+ua[i]);r=q;}break;} return r;}\
static void all_##T(void){char nm[40]; for(int k=0;k<40;k++){for(int r=0;r<6;r++){fill(r&1);bin_##T((T*)raw[0],(T*)raw[1],(T*)raw[2],(U*)raw[3],(U*)raw[1],(U*)raw[2],k,N-(r>>1)*5);h(raw[0],N*sizeof(T));h(raw[3],N*sizeof(T));}snprintf(nm,40,"%s.%d",#T,k);SHOW(nm);}\
for(int k=0;k<20;k++){for(int r=0;r<6;r++){fill(r&1);wide_##T((W*)raw[0],(T*)raw[1],(T*)raw[2],(UW*)raw[3],(U*)raw[1],(U*)raw[2],(T*)raw[4],(U*)raw[5],(W*)raw[6],(UW*)raw[7],k,N-(r>>1)*5);for(int q=0;q<6;q++)h(raw[q],N*sizeof(W));}snprintf(nm,40,"%s.w%d",#T,k);SHOW(nm);}\
for(int k=0;k<10;k++){for(int r=0;r<6;r++){fill(r&1);int64_t v=red_##T((T*)raw[1],(U*)raw[1],(T*)raw[2],k,N-(r>>1)*5);h(&v,8);}snprintf(nm,40,"%s.r%d",#T,k);SHOW(nm);}}
INTS(int8_t,uint8_t,int16_t,uint16_t,-128,127,255u,8)
INTS(int16_t,uint16_t,int32_t,uint32_t,-32768,32767,65535u,16)
INTS(int32_t,uint32_t,int64_t,uint64_t,INT32_MIN,INT32_MAX,4294967295u,32)
/* floats: NaNs are hashed as one value where C leaves them open, sign of zero is kept */
#define FLT(T,I,FN,NAME) \
NI static void f_##NAME(T*restrict o,const T*restrict a,const T*restrict b,const T*restrict c,I*restrict io,const I*restrict ia,int k,int n){switch(k){\
case 0:for(int i=0;i<n;i++)o[i]=a[i]+b[i];break;case 1:for(int i=0;i<n;i++)o[i]=a[i]-b[i];break;case 2:for(int i=0;i<n;i++)o[i]=a[i]*b[i];break;case 3:for(int i=0;i<n;i++)o[i]=a[i]/b[i];break;\
case 4:for(int i=0;i<n;i++)o[i]=FN(sqrt)(a[i]);break;case 5:for(int i=0;i<n;i++)o[i]=FN(fabs)(a[i]-b[i]);break;case 6:for(int i=0;i<n;i++)o[i]=-a[i];break;case 7:for(int i=0;i<n;i++)o[i]=FN(floor)(a[i]);break;\
case 8:for(int i=0;i<n;i++)o[i]=FN(ceil)(a[i]);break;case 9:for(int i=0;i<n;i++)o[i]=FN(trunc)(a[i]);break;case 10:for(int i=0;i<n;i++)o[i]=FN(round)(a[i]);break;case 11:for(int i=0;i<n;i++)o[i]=FN(rint)(a[i]);break;\
case 12:for(int i=0;i<n;i++)o[i]=__builtin_fma(a[i],b[i],c[i]);break;case 13:for(int i=0;i<n;i++)o[i]=FN(fma)(a[i],b[i],c[i]);break;case 14:for(int i=0;i<n;i++)o[i]=FN(fma)(-a[i],b[i],c[i]);break;case 15:for(int i=0;i<n;i++)o[i]=FN(fma)(-a[i],b[i],-c[i]);break;\
case 16:for(int i=0;i<n;i++)o[i]=FN(fma)(a[i],b[i],-c[i]);break;case 17:for(int i=0;i<n;i++)o[i]=a[i]>b[i]?a[i]:c[i];break;case 18:for(int i=0;i<n;i++)o[i]=a[i]>=b[i]?a[i]:c[i];break;case 19:for(int i=0;i<n;i++)o[i]=a[i]==b[i]?a[i]:c[i];break;\
case 20:for(int i=0;i<n;i++)o[i]=a[i]<0?b[i]:c[i];break;case 21:for(int i=0;i<n;i++)o[i]=(T)ia[i];break;case 22:for(int i=0;i<n;i++)o[i]=(T)(unsigned long long)(uint32_t)ia[i];break;\
case 23:for(int i=0;i<n;i++)io[i]=FN(fabs)(a[i])<1e9?(I)a[i]:0;break;case 24:for(int i=0;i<n;i++)io[i]=(I)FN(floor)(FN(fabs)(a[i])<1e9?a[i]*3:0);break;case 25:for(int i=0;i<n;i++)o[i]=(T)ia[i]/(T)65536;break;\
case 26:for(int i=0;i<n;i++)o[i]=FN(fmax)(isnan(a[i])?1:a[i],isnan(b[i])?2:b[i]);break;case 27:for(int i=0;i<n;i++)o[i]=FN(fmin)(isnan(a[i])?1:a[i],isnan(b[i])?2:b[i]);break;\
case 28:for(int i=0;i<n;i++)o[i]=-(a[i]*b[i]);break;case 29:for(int i=0;i<n;i++)o[i]=FN(copysign)(a[i],b[i]);break;}}\
static void fall_##NAME(void){char nm[40];for(int k=0;k<30;k++){for(int r=0;r<8;r++){fill(0);T*a[4];for(int q=0;q<4;q++){a[q]=(T*)raw[q];if(q||1)for(int i=0;i<N;i++){uint32_t z=rnd();static const double e[]={0.0,-0.0,1,-1,0.5,-0.5,1.5,2.5,-2.5,1e30,-1e30,1e-30,1e-310,3e9,-3e9,2147483648.0};\
 if((z&7)==0)a[q][i]=(T)e[(z>>3)&15];else if((z&7)==1)a[q][i]=(z&8)?INFINITY:-INFINITY;else if((z&7)<6)a[q][i]=(T)((double)(int32_t)rnd()/(double)(1u<<(z>>27)));}}\
 memset(raw[4],0,N*8);f_##NAME(a[0],a[1],a[2],a[3],(I*)raw[4],(I*)raw[5],k,N-(r>>1)*3);for(int i=0;i<N;i++){if(a[0][i]!=a[0][i])h("n",1);else h(&a[0][i],sizeof(T));}h(raw[4],N*sizeof(I));}snprintf(nm,40,"%s.%d",#NAME,k);SHOW(nm);}}
#define F32(x) x##f
#define F64(x) x
FLT(float,int32_t,F32,f32) FLT(double,int64_t,F64,f64)
NI static void sat(void){static const double e[]={0,-0.0,1e10,-1e10,3e9,1e19,-1e19,1.9e19,1e300,-1e300,-0.9,-1.5,4294967295.5,9223372036854775807.0};for(int i=0;i<14;i++){volatile double d=e[i];volatile float f=(float)e[i];
 #ifdef __aarch64__
 int64_t a;uint64_t b;int32_t c;uint32_t g;__asm__("fcvtzs %x0,%d1":"=r"(a):"w"((double)d));__asm__("fcvtzu %x0,%d1":"=r"(b):"w"((double)d));__asm__("fcvtzs %w0,%s1":"=r"(c):"w"((float)f));__asm__("fcvtzu %w0,%s1":"=r"(g):"w"((float)f));
 #else
 #define S(T,lo,hi,x) ((x)!=(x)?0:(x)<=(double)(lo)?(T)(lo):(x)>=(double)(hi)?(T)(hi):(T)(x))
 int64_t a=S(int64_t,INT64_MIN,INT64_MAX,d);uint64_t b=S(uint64_t,0,UINT64_MAX,d);int32_t c=S(int32_t,INT32_MIN,INT32_MAX,f);uint32_t g=S(uint32_t,0,UINT32_MAX,f);
 #endif
 h(&a,8);h(&b,8);h(&c,4);h(&g,4);}SHOW("saturate");volatile uint64_t u[]={0,1,~0ull,1ull<<63,(1ull<<63)+1025,0xffffffff,9007199254740993ull};for(int i=0;i<7;i++){double d=u[i];float f=u[i];float g=(uint32_t)u[i];h(&d,8);h(&f,4);h(&g,4);}SHOW("unsigned");}
NI static void nans(void){volatile double z=0,i=INFINITY;double a=z/z,b=i-i,c=z*i,d=sqrt(-1-z);
 #ifndef __aarch64__
 a=b=c=d=NAN;
 #endif
 h(&a,8);h(&b,8);h(&c,8);h(&d,8);SHOW("nan");}
#include <stdatomic.h>
NI static void atoms(void){
#define AT(T) {static _Atomic T v;atomic_store(&v,(T)rnd());for(int i=0;i<50;i++){T r=(T)rnd(),o;switch(i%10){case 0:o=atomic_fetch_add(&v,r);break;case 1:o=atomic_fetch_sub(&v,r);break;case 2:o=atomic_fetch_and(&v,r);break;case 3:o=atomic_fetch_or(&v,r);break;case 4:o=atomic_fetch_xor(&v,r);break;case 5:o=atomic_exchange(&v,r);break;case 6:o=atomic_load(&v);atomic_compare_exchange_strong(&v,&o,r);break;case 7:o=r;atomic_compare_exchange_strong(&v,&o,(T)1);break;case 8:o=__atomic_fetch_max((T*)&v,r,5);break;default:o=__atomic_fetch_min((T*)&v,r,5);}T n=atomic_load(&v);h(&o,sizeof o);h(&n,sizeof n);}}
AT(int8_t)AT(uint8_t)AT(int16_t)AT(uint16_t)AT(int32_t)AT(uint32_t)AT(int64_t)AT(uint64_t)
SHOW("atomics");
#ifdef __aarch64__
{static _Atomic unsigned __int128 v;unsigned __int128 e=0;int ok=atomic_compare_exchange_strong(&v,&e,((unsigned __int128)7<<64)|9);e=5;int no=atomic_compare_exchange_strong(&v,&e,1);uint64_t w[2];memcpy(w,&e,16);h(&ok,4);h(&no,4);h(w,16);}
#else
{int ok=1,no=0;uint64_t w[2]={9,7};h(&ok,4);h(&no,4);h(w,16);}
#endif
SHOW("cas128");}
NI static uint64_t scal(uint64_t a,uint64_t b){int64_t x=a,y=b;uint32_t p=a,q=b;int32_t i=a,j=b;uint64_t r=0;r+=__builtin_bswap64(a)^__builtin_bitreverse64(b);r=r*31+__builtin_bitreverse32(p);r=r*31+(b?a/b:7)+(q?p%q:3);r=r*31+((y&&!(x==INT64_MIN&&y==-1))?x/y:1);r=r*31+((unsigned __int128)a*b>>64);r=r*31+(uint64_t)((__int128)x*y>>64);r=r*31+(uint64_t)((int64_t)i*j)+(uint64_t)p*q;r=r*31+((a>>(b&63))|(a<<((64-b)&63)));r=r*31+(uint32_t)(i>>(q&31));r=r*31+((a>>13)&0x3ff)+(uint64_t)(x<<20>>50);r=r*31+(a>b)+2*(x>y)+4*(p>q)+8*(i>j)+16*(a==b);unsigned __int128 s=((unsigned __int128)a<<64|b)-((unsigned __int128)b<<64|a);r=r*31+(uint64_t)(s>>64)+(uint64_t)s;r=r*31+(a>5&&b<100?a:x<0||y>3?b:~a);r=r*31+__builtin_clzll(a|1)+__builtin_ctzll(b|1ull<<63)+__builtin_clrsbll(x);return r;}
int main(void){H=14695981039346656037ull;all_int8_t();all_int16_t();all_int32_t();fall_f32();fall_f64();sat();nans();atoms();
for(int i=0;i<200000;i++){uint64_t a=(uint64_t)rnd()<<32|rnd(),b=(uint64_t)rnd()<<32|rnd();if(i&1)a>>=(rnd()&63);if(i&2)b>>=(rnd()&63);if(i%17==0)a=-(int64_t)(rnd()&7);uint64_t r=scal(a,b);h(&r,8);}SHOW("scalar");
for(int i=0;i<300;i++){double d=(double)(int32_t)rnd()/(1<<(rnd()&30));char b[200];int n=snprintf(b,200,"%.10g %a %.3f %e",d,d,d,(float)d);h(b,n);double w[]={sin(d),cos(d),exp(fmod(d,20)),log(fabs(d)+1),pow(fabs(d),0.3)};for(int k=0;k<5;k++){float g=(float)w[k];n=snprintf(b,200,"%.5g",g);h(b,n);}}SHOW("printf+math");return 0;}
