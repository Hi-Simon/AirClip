// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include <vector>
namespace nc {
enum class Format { Pdf, Zip, Png, Jpeg, Gif, Heic, Movie, Audio, Wave, Text };
struct Kind{const wchar_t* ext;Format fmt;};
#define NC_WIDE(x) L##x
#define NC_KIND(ext,uti,fmt) {NC_WIDE(#ext),Format::fmt},
constexpr Kind kinds[]={
#include "kinds.inc"
};
#undef NC_KIND
struct File {
    DWORD kind{},size{MAXDWORD};
    bool valid() const {
        return kind && kind<=std::size(kinds) &&
            (size==MAXDWORD || (size<=maxBytes && (size || kinds[kind-1].fmt==Format::Text) &&
            (kind!=1 || size>=15)));
    }
};
static_assert(sizeof(File)==8);
struct Digest {
    BCRYPT_ALG_HANDLE alg{};
    BCRYPT_HASH_HANDLE value{};
    Digest(){
        if(!BCRYPT_SUCCESS(BCryptOpenAlgorithmProvider(&alg,BCRYPT_SHA256_ALGORITHM,nullptr,0))){alg=nullptr;return;}
        if(!BCRYPT_SUCCESS(BCryptCreateHash(alg,&value,nullptr,0,nullptr,0,0)))value=nullptr;
    }
    ~Digest(){if(value)BCryptDestroyHash(value);if(alg)BCryptCloseAlgorithmProvider(alg,0);}
    Digest(const Digest&)=delete;
    bool update(BYTE* p,DWORD n){return value && BCRYPT_SUCCESS(BCryptHashData(value,p,n,0));}
    bool finish(Hash& out){return value && BCRYPT_SUCCESS(BCryptFinishHash(value,out.data(),static_cast<ULONG>(out.size()),0));}
};
// 文件签名只用于拒绝明显的类型不符，不等价于恶意内容扫描。只记头部和 PDF 结尾。
// 文本类必须是有效 UTF-8，禁止嵌入 NUL。
struct Inspect {
    Format fmt;
    BYTE first[16]{},last[5]{};
    unsigned got{},need{},min{},max{};
    bool gap{};
    explicit Inspect(DWORD kind):fmt(kinds[kind-1].fmt){}
    ~Inspect(){SecureZeroMemory(first,sizeof first);SecureZeroMemory(last,sizeof last);}
    bool update(const BYTE* p,DWORD n){
        if(got<sizeof first){
            auto count=std::min<DWORD>(n,static_cast<DWORD>(sizeof first)-got);
            memcpy(first+got,p,count);got+=count;
        }
        if(fmt==Format::Text){
            for(DWORD i=0;i<n;++i){
                auto c=p[i];
                if(need){
                    if(c<min||c>max)return false;
                    --need;min=128;max=191;
                }else if(!c)return false;
                else if(c>=128){
                    if(c<194||c>244)return false;
                    need=c<224?1:c<240?2:3;
                    min=c==224?160:c==240?144:128;
                    max=c==237?159:c==244?143:191;
                }
            }
        }
        if(fmt==Format::Pdf){
            auto tail=n;
            while(tail&&(p[tail-1]==32||p[tail-1]==9||p[tail-1]==10||p[tail-1]==12||p[tail-1]==13))--tail;
            if(tail){
                // 上一块末尾的空白仅在确实到了文件末尾时才能忽略。
                if(gap)SecureZeroMemory(last,sizeof last);
                auto count=std::min<DWORD>(tail,5);
                memmove(last,last+count,5-count);
                memcpy(last+5-count,p+tail-count,count);
            }
            if(n)gap=tail<n;
        }
        return true;
    }
    bool valid(bool complete=true)const{
        auto p=first;
        switch(fmt){
        case Format::Pdf:return got>=9 && !memcmp(p,"%PDF-",5) && (p[5]=='1'||p[5]=='2')
            &&p[6]=='.'&&p[7]>='0'&&p[7]<='9'&&(p[8]=='\n'||p[8]=='\r')&&(!complete||!memcmp(last,"%%EOF",5));
        case Format::Zip:return got>=4&&(!memcmp(p,"PK\3\4",4)||!memcmp(p,"PK\5\6",4)||!memcmp(p,"PK\7\10",4));
        case Format::Png:return got>=8&&!memcmp(p,"\x89PNG\r\n\32\n",8);
        case Format::Jpeg:return got>=3&&p[0]==255&&p[1]==216&&p[2]==255;
        case Format::Gif:return got>=6&&(!memcmp(p,"GIF89a",6)||!memcmp(p,"GIF87a",6));
        case Format::Heic:return got>=12&&!memcmp(p+4,"ftyp",4)&&(!memcmp(p+8,"hei",3)||!memcmp(p+8,"mif1",4));
        case Format::Movie:return got>=8&&(!memcmp(p+4,"ftyp",4)||!memcmp(p+4,"moov",4)||!memcmp(p+4,"mdat",4));
        case Format::Audio:return got>=3&&(!memcmp(p,"ID3",3)||(p[0]==255&&(p[1]&224)==224));
        case Format::Wave:return got>=12&&!memcmp(p,"RIFF",4)&&!memcmp(p+8,"WAVE",4);
        case Format::Text:return !complete||!need;
        }
        return false;
    }
};

// 资源管理器可能回退、克隆、乱序 Read。使用无名称、不可继承的页文件映射，
// 只提交实际收到的块，每次至多映射 64 KiB，不在用户磁盘生成明文临时文件。
struct Content{
    Handle data;
    DWORD size{};
    bool verified{};
    Content()=default;
    Content(const Content&)=delete;
    ~Content(){erase();}
    void erase(){verified=false;data.reset();size=0;}
    bool prepare(DWORD n){
        size=n;
        if(!n)return true;
        data.reset(CreateFileMappingW(INVALID_HANDLE_VALUE,nullptr,PAGE_READWRITE|SEC_RESERVE,0,n,nullptr));
        return static_cast<bool>(data);
    }
    bool put(DWORD at,const BYTE* src,DWORD n){
        if(at%blockSize||!data||n>blockSize||at>size||n>size-at)return false;
        void* p=MapViewOfFile(data.h,FILE_MAP_WRITE,0,at,n);
        if(!p)return false;
        bool ok=VirtualAlloc(p,n,MEM_COMMIT,PAGE_READWRITE)!=nullptr;
        if(ok)memcpy(p,src,n);
        UnmapViewOfFile(p);
        return ok;
    }
    bool read(DWORD at,BYTE* dst,DWORD n)const{
        if(!verified||at>size||n>size-at)return false;
        while(n){
            auto delta=at%blockSize;
            auto piece=std::min<DWORD>(n,blockSize-delta);
            auto p=static_cast<const BYTE*>(MapViewOfFile(data.h,FILE_MAP_READ,0,at-delta,delta+piece));
            if(!p)return false;
            memcpy(dst,p+delta,piece);UnmapViewOfFile(p);
            dst+=piece;at+=piece;n-=piece;
        }
        return true;
    }
};
struct Scratch{
    std::unique_ptr<BYTE[]> data;
    explicit Scratch(bool needed=true):data(needed?new(std::nothrow)BYTE[blockSize]:nullptr){}
    ~Scratch(){if(data)SecureZeroMemory(data.get(),blockSize);}
};
}
