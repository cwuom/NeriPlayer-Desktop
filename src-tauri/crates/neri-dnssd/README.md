[English](#english) | [中文](#中文)

# neri-dnssd

## 中文

macOS 系统 DNS-SD（mDNSResponder）的最小封装，供局域网一起听注册和浏览房间。macOS 15 起，本地网络隐私会拦截第三方进程自建 5353 套接字收组播，自己实现的 mDNS 只能收到本机的包；交给系统守护进程收发就不受影响（Apple TN3179）。应用的 `Info.plist` 需要在 `NSBonjourServices` 里声明用到的服务类型。

| 模块 | 职责 |
| --- | --- |
| `txt` | TXT 记录编解码（所有平台） |
| `register` | `Registration`：持有期间注册服务，释放即注销 |
| `browse` | `Browser`：在专用线程里浏览、解析服务并取 IPv4 地址，释放即停止 |

只在 macOS 上编译 FFI 部分；其他平台的发现仍由 `neri-lanltw` 用 mdns-sd 实现。

```bash
cargo test -p neri-dnssd
```

## English

A minimal wrapper over the macOS system DNS-SD (mDNSResponder), used by LAN Listen Together to register and browse rooms. Since macOS 15, local network privacy stops third-party processes from receiving multicast on their own port 5353 sockets, so a self-hosted mDNS stack only sees its own packets; the system daemon is not affected (Apple TN3179). The app's `Info.plist` must list the service type in `NSBonjourServices`.

| Module | Responsibility |
| --- | --- |
| `txt` | TXT record encoding and decoding (all platforms) |
| `register` | `Registration`: keeps a service registered until dropped |
| `browse` | `Browser`: browses, resolves, and looks up IPv4 addresses on a dedicated thread until dropped |

The FFI parts compile on macOS only; other platforms keep using mdns-sd inside `neri-lanltw`.

```bash
cargo test -p neri-dnssd
```
