import type { Metadata } from "next";
import Providers from "./Providers";
import "./globals.css";

export const metadata: Metadata = {
  title: "Apple Music",
  description: "Apple Music player and downloader",
};

// Bootstrapping runs before hydration: theme, overlay-titlebar class and the
// per-launch desktop API token injected by the Tauri shell. Wrapping fetch /
// WebSocket in the desktop host attaches the token to every same-origin API
// call without touching individual components.
const BOOTSTRAP = `
(function(){
  try{
    var t=localStorage.getItem('amdl_theme');
    if(t==='light'||t==='dark'){document.documentElement.setAttribute('data-theme',t);}
    if(window.__TAURI_INTERNALS__){
      document.documentElement.classList.add('is-tauri');
      if(/Mac/i.test(navigator.platform||navigator.userAgent||'')){
        document.documentElement.classList.add('is-tauri-macos');
      }
      var origFetch = window.fetch.bind(window);
      window.fetch = function(input, init){
        if(window.__AMDL_TOKEN__ && typeof input === 'string' && /^\\/api\\//.test(input)){
          var headers = new Headers(init && init.headers);
          if(!headers.has('x-amdl-token')) headers.set('x-amdl-token', window.__AMDL_TOKEN__);
          init = Object.assign({}, init, { headers: headers });
        }
        return origFetch(input, init);
      };
      var OrigWS = window.WebSocket;
      function TokenWS(url, protocols){
        if(window.__AMDL_TOKEN__ && typeof url === 'string' && url.indexOf('/api/ws/') !== -1){
          url += (url.indexOf('?') === -1 ? '?' : '&') + 'token=' + encodeURIComponent(window.__AMDL_TOKEN__);
        }
        return arguments.length > 1 ? new OrigWS(url, protocols) : new OrigWS(url);
      }
      TokenWS.prototype = OrigWS.prototype;
      TokenWS.CONNECTING = OrigWS.CONNECTING;
      TokenWS.OPEN = OrigWS.OPEN;
      TokenWS.CLOSING = OrigWS.CLOSING;
      TokenWS.CLOSED = OrigWS.CLOSED;
      window.WebSocket = TokenWS;
    }
  }catch(e){}
})();`;

export default function RootLayout({
  children,
}: Readonly<{
  children: React.ReactNode;
}>) {
  return (
    <html lang="zh-CN" className="h-full antialiased" suppressHydrationWarning>
      <head>
        <script dangerouslySetInnerHTML={{ __html: BOOTSTRAP }} />
      </head>
      <body className="min-h-full">
        <Providers>{children}</Providers>
      </body>
    </html>
  );
}
