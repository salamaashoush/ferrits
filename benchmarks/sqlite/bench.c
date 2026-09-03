#include "sqlite3.h"
#include <stdio.h>
#include <time.h>
#include <string.h>
static double ms(struct timespec a, struct timespec b){return (b.tv_sec-a.tv_sec)*1e3+(b.tv_nsec-a.tv_nsec)/1e6;}
int main(void){
  sqlite3 *db; sqlite3_open(":memory:", &db);
  sqlite3_exec(db,"CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, v REAL)",0,0,0);
  sqlite3_exec(db,"CREATE TABLE s (id INTEGER NOT NULL, name TEXT NOT NULL, v REAL NOT NULL) STRICT",0,0,0);
  sqlite3_stmt *ins; sqlite3_prepare_v2(db,"INSERT INTO t (id,name,v) VALUES (?,?,?)",-1,&ins,0);
  const int N=100000; char buf[32]; struct timespec a,b;
  clock_gettime(CLOCK_MONOTONIC,&a);
  sqlite3_exec(db,"BEGIN",0,0,0);
  for(int i=0;i<N;i++){int n=snprintf(buf,sizeof buf,"row-%d",i);
    sqlite3_bind_int(ins,1,i); sqlite3_bind_text(ins,2,buf,n,SQLITE_TRANSIENT); sqlite3_bind_double(ins,3,i*1.5);
    sqlite3_step(ins); sqlite3_reset(ins);}
  sqlite3_exec(db,"COMMIT",0,0,0);
  clock_gettime(CLOCK_MONOTONIC,&b);
  printf("sqlite_insert:%.0f\n", ms(a,b));
  sqlite3_stmt *get; sqlite3_prepare_v2(db,"SELECT name, v FROM t WHERE id = ?",-1,&get,0);
  double acc=0;
  for(int w=0;w<20000;w++){sqlite3_bind_int(get,1,w%N); sqlite3_step(get); sqlite3_reset(get);}
  clock_gettime(CLOCK_MONOTONIC,&a);
  for(int i=0;i<N;i++){sqlite3_bind_int(get,1,i); sqlite3_step(get);
    const unsigned char *s=sqlite3_column_text(get,0); acc+=sqlite3_column_double(get,1)+(s[0]?0:1); sqlite3_reset(get);}
  clock_gettime(CLOCK_MONOTONIC,&b);
  printf("sqlite_get:%.0f\n", ms(a,b));
  // Twenty passes rather than one, for the reason `bench.ts` says: a single
  // pass over a hundred thousand rows quantises to ten nanoseconds a row.
  const int R=20;
  sqlite3_stmt *all; sqlite3_prepare_v2(db,"SELECT id, name, v FROM t",-1,&all,0);
  int c=0; double got=acc; acc=0; clock_gettime(CLOCK_MONOTONIC,&a);
  for(int r=0;r<R;r++){c=0; sqlite3_reset(all);
    while(sqlite3_step(all)==SQLITE_ROW){c++; acc+=sqlite3_column_int(all,0)+sqlite3_column_double(all,2)+strlen((const char*)sqlite3_column_text(all,1));}}
  clock_gettime(CLOCK_MONOTONIC,&b);
  printf("sqlite_all:%.0f\n", ms(a,b));
  // The same statement over a STRICT table. Nothing changes here: sqlite reads
  // a column the same way whatever the table promised, and the promise is
  // something only a compiler that read the schema can spend.
  sqlite3_exec(db,"INSERT INTO s SELECT id, name, v FROM t",0,0,0);
  sqlite3_stmt *st; sqlite3_prepare_v2(db,"SELECT id, name, v FROM s",-1,&st,0);
  int sc=0; double sacc=0; clock_gettime(CLOCK_MONOTONIC,&a);
  for(int r=0;r<R;r++){sc=0; sqlite3_reset(st);
    while(sqlite3_step(st)==SQLITE_ROW){sc++; sacc+=sqlite3_column_int(st,0)+sqlite3_column_double(st,2)+strlen((const char*)sqlite3_column_text(st,1));}}
  clock_gettime(CLOCK_MONOTONIC,&b);
  printf("sqlite_strict:%.0f\ncheck:%.0f %d %d\n", ms(a,b), got, c, sc);
  (void)sacc;
  return 0;
}
