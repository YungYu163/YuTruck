; YestPlay 安裝程式的自家步驟（Tauri 的 `bundle.windows.nsis.installerHooks`，見 tauri.release.conf.json）。
; 本檔在安裝程式的語言定義之前載入，訊息按執行時的 $LANGUAGE 挑選。

!include LogicLib.nsh

; WebView2 Runtime 在 EdgeUpdate 登記的識別碼（安裝程式自身的 `WEBVIEW2APPGUID` 在本檔之後才定義；
; 測試時可改給一個任何電腦都沒有的識別碼）。
!ifndef YESTPLAY_WEBVIEW2
  !define YESTPLAY_WEBVIEW2 "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
!endif
; 以下變數屬本檔專用，不動安裝程式自身的暫存器。
Var YestPlayWebView2
Var YestPlayMessage
Var YestPlayVersion
Var YestPlayChannel
Var YestPlayGuid

; Edge 的預覽通道（Beta、Dev、Canary）：沒有 WebView2 Runtime 時，WebView2 亦可借這些通道運行。
!define YESTPLAY_EDGE_BETA "{2CD8A007-E189-409D-A2C8-9AF4EF3C72AA}"
!define YESTPLAY_EDGE_DEV "{0D50BFEC-CD6A-4F9A-964C-C7416E3ACB10}"
!define YESTPLAY_EDGE_CANARY "{65C35B14-6C1D-4122-AC46-7148CC9D6497}"
!define YESTPLAY_WEBVIEW2_PAGE "https://developer.microsoft.com/microsoft-edge/webview2/"

; 判斷這台電腦的 WebView2 能否運行，結果寫入 $YestPlayWebView2（"found" 或空字串）：查 EdgeUpdate
; 登記的 Runtime 版本（先全機、後目前用戶），並確認該版本資料夾內的主程式真的存在；或查 Edge
; 預覽通道有否登記。只看登錄表並不足夠：WebView2 檔案被移除工具刪掉的電腦仍留有登記項，
; 安裝程式自身的檢查會誤判為已安裝，程式一啟動便因建不出 webview 而停下（0x80070002）。
Function YestPlayFindWebView2
  StrCpy $YestPlayWebView2 ""
  ; Runtime 的全機登記位置：64 位元 Windows 在 WOW6432Node 之下，須在此寫明，因為安裝程式讀的是
  ; 64 位元檢視（Tauri 的 .onInit 已設定；只寫一般路徑會找不到）；找不到再查 32 位元 Windows 的位置。
  ReadRegStr $YestPlayVersion HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\${YESTPLAY_WEBVIEW2}" "pv"
  ${If} $YestPlayVersion == ""
    ReadRegStr $YestPlayVersion HKLM "SOFTWARE\Microsoft\EdgeUpdate\Clients\${YESTPLAY_WEBVIEW2}" "pv"
  ${EndIf}
  ${If} $YestPlayVersion != ""
  ${AndIf} ${FileExists} "$PROGRAMFILES32\Microsoft\EdgeWebView\Application\$YestPlayVersion\msedgewebview2.exe"
    StrCpy $YestPlayWebView2 "found"
    Return
  ${EndIf}
  ReadRegStr $YestPlayVersion HKCU "SOFTWARE\Microsoft\EdgeUpdate\Clients\${YESTPLAY_WEBVIEW2}" "pv"
  ${If} $YestPlayVersion != ""
  ${AndIf} ${FileExists} "$LOCALAPPDATA\Microsoft\EdgeWebView\Application\$YestPlayVersion\msedgewebview2.exe"
    StrCpy $YestPlayWebView2 "found"
    Return
  ${EndIf}
  ${ForEach} $YestPlayChannel 1 3 + 1
    ${If} $YestPlayChannel = 1
      StrCpy $YestPlayGuid "${YESTPLAY_EDGE_BETA}"
    ${ElseIf} $YestPlayChannel = 2
      StrCpy $YestPlayGuid "${YESTPLAY_EDGE_DEV}"
    ${Else}
      StrCpy $YestPlayGuid "${YESTPLAY_EDGE_CANARY}"
    ${EndIf}
    ReadRegStr $YestPlayVersion HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\$YestPlayGuid" "pv"
    ${If} $YestPlayVersion == ""
      ReadRegStr $YestPlayVersion HKLM "SOFTWARE\Microsoft\EdgeUpdate\Clients\$YestPlayGuid" "pv"
    ${EndIf}
    ${If} $YestPlayVersion == ""
      ReadRegStr $YestPlayVersion HKCU "SOFTWARE\Microsoft\EdgeUpdate\Clients\$YestPlayGuid" "pv"
    ${EndIf}
    ${If} $YestPlayVersion != ""
    ${AndIf} $YestPlayVersion != "0.0.0.0"
      StrCpy $YestPlayWebView2 "found"
      Return
    ${EndIf}
  ${Next}
FunctionEnd

; WebView2 不能運行時的提示訊息，寫入 $YestPlayMessage，按安裝程式語言挑選（未列出的語言用英文）。
Function YestPlayWebView2Message
  ${Select} $LANGUAGE
    ${Case} 1055 ; Turkish
      StrCpy $YestPlayMessage "YestPlay için Microsoft Edge WebView2 Runtime gerekiyor; bu bilgisayarda çalışmıyor (eksik ya da bozuk). Microsoft'un sayfasından kurun, sonra YestPlay kurulumunu yeniden çalıştırın.$\n$\nMicrosoft'un sayfası şimdi açılsın mı?"
    ${Case} 1031 ; German
      StrCpy $YestPlayMessage "YestPlay braucht die Microsoft Edge WebView2 Runtime, und sie funktioniert auf diesem PC nicht (sie fehlt oder ist beschädigt). Installiere sie von Microsofts Seite und starte danach das YestPlay-Setup erneut.$\n$\nMicrosofts Seite jetzt öffnen?"
    ${Case} 1036 ; French
      StrCpy $YestPlayMessage "YestPlay a besoin de Microsoft Edge WebView2 Runtime, qui ne fonctionne pas sur ce PC (absent ou endommagé). Installez-le depuis la page de Microsoft, puis relancez l’installation de YestPlay.$\n$\nOuvrir la page de Microsoft maintenant ?"
    ${Case} 1034 ; Spanish
      StrCpy $YestPlayMessage "YestPlay necesita Microsoft Edge WebView2 Runtime, que no funciona en este PC (falta o está dañado). Instálalo desde la página de Microsoft y vuelve a ejecutar la instalación de YestPlay.$\n$\n¿Abrir ahora la página de Microsoft?"
    ${Case} 3082 ; Spanish (international)
      StrCpy $YestPlayMessage "YestPlay necesita Microsoft Edge WebView2 Runtime, que no funciona en este PC (falta o está dañado). Instálalo desde la página de Microsoft y vuelve a ejecutar la instalación de YestPlay.$\n$\n¿Abrir ahora la página de Microsoft?"
    ${Case} 1040 ; Italian
      StrCpy $YestPlayMessage "YestPlay ha bisogno di Microsoft Edge WebView2 Runtime, che su questo PC non funziona (manca o è danneggiato). Installalo dalla pagina di Microsoft, poi avvia di nuovo l’installazione di YestPlay.$\n$\nAprire ora la pagina di Microsoft?"
    ${Case} 1046 ; Portuguese (Brazil)
      StrCpy $YestPlayMessage "O YestPlay precisa do Microsoft Edge WebView2 Runtime, que não está funcionando neste PC (ausente ou danificado). Instale-o pela página da Microsoft e execute a instalação do YestPlay novamente.$\n$\nAbrir a página da Microsoft agora?"
    ${Case} 2070 ; Portuguese
      StrCpy $YestPlayMessage "O YestPlay precisa do Microsoft Edge WebView2 Runtime, que não está a funcionar neste PC (em falta ou danificado). Instale-o a partir da página da Microsoft e execute novamente a instalação do YestPlay.$\n$\nAbrir agora a página da Microsoft?"
    ${Case} 1043 ; Dutch
      StrCpy $YestPlayMessage "YestPlay heeft Microsoft Edge WebView2 Runtime nodig, en die werkt niet op deze pc (ontbreekt of is beschadigd). Installeer het via de pagina van Microsoft en start daarna de installatie van YestPlay opnieuw.$\n$\nDe pagina van Microsoft nu openen?"
    ${Case} 1045 ; Polish
      StrCpy $YestPlayMessage "YestPlay potrzebuje Microsoft Edge WebView2 Runtime, który nie działa na tym komputerze (brak go lub jest uszkodzony). Zainstaluj go ze strony Microsoftu, a potem uruchom instalację YestPlay ponownie.$\n$\nOtworzyć teraz stronę Microsoftu?"
    ${Case} 1049 ; Russian
      StrCpy $YestPlayMessage "YestPlay нужен Microsoft Edge WebView2 Runtime, а на этом компьютере он не работает (отсутствует или повреждён). Установите его со страницы Microsoft, затем снова запустите установку YestPlay.$\n$\nОткрыть страницу Microsoft сейчас?"
    ${Case} 1058 ; Ukrainian
      StrCpy $YestPlayMessage "YestPlay потрібен Microsoft Edge WebView2 Runtime, але на цьому комп’ютері він не працює (відсутній або пошкоджений). Встановіть його зі сторінки Microsoft, потім знову запустіть встановлення YestPlay.$\n$\nВідкрити сторінку Microsoft зараз?"
    ${Case} 1029 ; Czech
      StrCpy $YestPlayMessage "YestPlay potřebuje Microsoft Edge WebView2 Runtime, který na tomto počítači nefunguje (chybí nebo je poškozený). Nainstalujte ho ze stránky Microsoftu a pak spusťte instalaci YestPlay znovu.$\n$\nOtevřít stránku Microsoftu?"
    ${Case} 1051 ; Slovak
      StrCpy $YestPlayMessage "YestPlay potrebuje Microsoft Edge WebView2 Runtime, ktorý na tomto počítači nefunguje (chýba alebo je poškodený). Nainštalujte ho zo stránky Microsoftu a potom znova spustite inštaláciu YestPlay.$\n$\nOtvoriť stránku Microsoftu?"
    ${Case} 1026 ; Bulgarian
      StrCpy $YestPlayMessage "YestPlay се нуждае от Microsoft Edge WebView2 Runtime, който не работи на този компютър (липсва или е повреден). Инсталирайте го от страницата на Microsoft и след това стартирайте инсталацията на YestPlay отново.$\n$\nДа се отвори ли страницата на Microsoft сега?"
    ${Case} 1050 ; Croatian
      StrCpy $YestPlayMessage "YestPlay treba Microsoft Edge WebView2 Runtime, a on na ovom računalu ne radi (nedostaje ili je oštećen). Instalirajte ga sa stranice Microsofta, zatim ponovno pokrenite instalaciju YestPlaya.$\n$\nOtvoriti Microsoftovu stranicu sada?"
    ${Case} 1060 ; Slovenian
      StrCpy $YestPlayMessage "YestPlay potrebuje Microsoft Edge WebView2 Runtime, ki v tem računalniku ne deluje (manjka ali je poškodovan). Namestite ga s strani Microsofta in nato znova zaženite namestitev YestPlaya.$\n$\nŽelite zdaj odpreti Microsoftovo stran?"
    ${Case} 3098 ; Serbian (Cyrillic)
      StrCpy $YestPlayMessage "YestPlay-у је потребан Microsoft Edge WebView2 Runtime, а на овом рачунару не ради (недостаје или је оштећен). Инсталирајте га са Microsoft-ове странице, па поново покрените инсталацију YestPlay-а.$\n$\nОтворити Microsoft-ову страницу сада?"
    ${Case} 2074 ; Serbian (Latin)
      StrCpy $YestPlayMessage "YestPlay-u je potreban Microsoft Edge WebView2 Runtime, a na ovom računaru ne radi (nedostaje ili je oštećen). Instalirajte ga sa Microsoft-ove stranice, pa ponovo pokrenite instalaciju YestPlay-a.$\n$\nOtvoriti Microsoft-ovu stranicu sada?"
    ${Case} 1071 ; Macedonian
      StrCpy $YestPlayMessage "На YestPlay му треба Microsoft Edge WebView2 Runtime, а на овој компјутер не работи (недостасува или е оштетен). Инсталирајте го од страницата на Microsoft, па повторно стартувајте ја инсталацијата на YestPlay.$\n$\nДа се отвори ли страницата на Microsoft сега?"
    ${Case} 1030 ; Danish
      StrCpy $YestPlayMessage "YestPlay skal bruge Microsoft Edge WebView2 Runtime, og den virker ikke på denne pc (den mangler eller er beskadiget). Installer den fra Microsofts side, og kør derefter YestPlays installation igen.$\n$\nÅbn Microsofts side nu?"
    ${Case} 1053 ; Swedish
      StrCpy $YestPlayMessage "YestPlay behöver Microsoft Edge WebView2 Runtime, och den fungerar inte på den här datorn (saknas eller är skadad). Installera den från Microsofts sida och kör sedan YestPlays installation igen.$\n$\nÖppna Microsofts sida nu?"
    ${Case} 1044 ; Norwegian
      StrCpy $YestPlayMessage "YestPlay trenger Microsoft Edge WebView2 Runtime, og den virker ikke på denne PC-en (mangler eller er skadet). Installer den fra Microsofts side, og kjør deretter YestPlays installasjon på nytt.$\n$\nÅpne Microsofts side nå?"
    ${Case} 1035 ; Finnish
      StrCpy $YestPlayMessage "YestPlay tarvitsee Microsoft Edge WebView2 Runtimen, joka ei toimi tässä tietokoneessa (puuttuu tai on vioittunut). Asenna se Microsoftin sivulta ja suorita sitten YestPlayn asennus uudelleen.$\n$\nAvataanko Microsoftin sivu nyt?"
    ${Case} 1061 ; Estonian
      StrCpy $YestPlayMessage "YestPlay vajab Microsoft Edge WebView2 Runtime’i, mis selles arvutis ei tööta (puudub või on kahjustatud). Paigalda see Microsofti lehelt ja käivita seejärel YestPlay paigaldus uuesti.$\n$\nKas avada Microsofti leht kohe?"
    ${Case} 1062 ; Latvian
      StrCpy $YestPlayMessage "YestPlay nepieciešams Microsoft Edge WebView2 Runtime, bet šajā datorā tas nedarbojas (trūkst vai ir bojāts). Instalējiet to no Microsoft lapas un pēc tam vēlreiz palaidiet YestPlay instalēšanu.$\n$\nVai atvērt Microsoft lapu tagad?"
    ${Case} 1063 ; Lithuanian
      StrCpy $YestPlayMessage "YestPlay reikia Microsoft Edge WebView2 Runtime, bet šiame kompiuteryje jis neveikia (jo nėra arba jis sugadintas). Įdiekite jį iš Microsoft puslapio, tada vėl paleiskite YestPlay diegimą.$\n$\nAtidaryti Microsoft puslapį dabar?"
    ${Case} 1038 ; Hungarian
      StrCpy $YestPlayMessage "A YestPlayhez Microsoft Edge WebView2 Runtime kell, ami ezen a gépen nem működik (hiányzik vagy sérült). Telepítse a Microsoft oldaláról, majd futtassa újra a YestPlay telepítőjét.$\n$\nMegnyitja most a Microsoft oldalát?"
    ${Case} 1048 ; Romanian
      StrCpy $YestPlayMessage "YestPlay are nevoie de Microsoft Edge WebView2 Runtime, care nu funcționează pe acest PC (lipsește sau este deteriorat). Instalați-l de pe pagina Microsoft, apoi rulați din nou instalarea YestPlay.$\n$\nDeschideți acum pagina Microsoft?"
    ${Case} 1032 ; Greek
      StrCpy $YestPlayMessage "Το YestPlay χρειάζεται το Microsoft Edge WebView2 Runtime, που δεν λειτουργεί σε αυτόν τον υπολογιστή (λείπει ή είναι κατεστραμμένο). Εγκαταστήστε το από τη σελίδα της Microsoft και μετά εκτελέστε ξανά την εγκατάσταση του YestPlay.$\n$\nΆνοιγμα της σελίδας της Microsoft τώρα;"
    ${Case} 1027 ; Catalan
      StrCpy $YestPlayMessage "El YestPlay necessita el Microsoft Edge WebView2 Runtime, que no funciona en aquest PC (hi falta o està malmès). Instal·la’l des de la pàgina de Microsoft i torna a executar la instal·lació del YestPlay.$\n$\nVols obrir ara la pàgina de Microsoft?"
    ${Case} 1069 ; Basque
      StrCpy $YestPlayMessage "YestPlay-k Microsoft Edge WebView2 Runtime behar du, eta ordenagailu honetan ez dabil (falta da edo hondatuta dago). Instalatu Microsoft-en orritik, eta exekutatu berriro YestPlay-ren instalazioa.$\n$\nMicrosoft-en orria orain ireki?"
    ${Case} 1110 ; Galician
      StrCpy $YestPlayMessage "YestPlay necesita Microsoft Edge WebView2 Runtime, que non funciona neste PC (falta ou está danado). Instálao desde a páxina de Microsoft e volve executar a instalación de YestPlay.$\n$\nAbrir agora a páxina de Microsoft?"
    ${Case} 1079 ; Georgian
      StrCpy $YestPlayMessage "YestPlay-ს სჭირდება Microsoft Edge WebView2 Runtime, რომელიც ამ კომპიუტერზე არ მუშაობს (აკლია ან დაზიანებულია). დააინსტალირეთ Microsoft-ის გვერდიდან და შემდეგ თავიდან გაუშვით YestPlay-ის ინსტალაცია.$\n$\nგაიხსნას Microsoft-ის გვერდი ახლა?"
    ${Case} 1041 ; Japanese
      StrCpy $YestPlayMessage "YestPlay には Microsoft Edge WebView2 Runtime が必要ですが、この PC では動作していません（見つからないか、壊れています）。Microsoft のページからインストールしてから、YestPlay のセットアップをもう一度実行してください。$\n$\nMicrosoft のページを今すぐ開きますか？"
    ${Case} 1042 ; Korean
      StrCpy $YestPlayMessage "YestPlay에는 Microsoft Edge WebView2 Runtime이 필요하지만 이 PC에서 작동하지 않습니다(없거나 손상됨). Microsoft 페이지에서 설치한 다음 YestPlay 설치를 다시 실행하세요.$\n$\n지금 Microsoft 페이지를 열까요?"
    ${Case} 2052 ; Chinese (Simplified)
      StrCpy $YestPlayMessage "YestPlay 需要 Microsoft Edge WebView2 Runtime，但它在这台电脑上无法运行（缺失或已损坏）。请从 Microsoft 的页面安装它，然后重新运行 YestPlay 安装程序。$\n$\n现在打开 Microsoft 的页面吗？"
    ${Case} 1028 ; Chinese (Traditional)
      StrCpy $YestPlayMessage "YestPlay 需要 Microsoft Edge WebView2 Runtime，但它在這台電腦上無法執行（缺少或已損毀）。請從 Microsoft 的網頁安裝，然後重新執行 YestPlay 安裝程式。$\n$\n現在開啟 Microsoft 的網頁嗎？"
    ${Case} 1066 ; Vietnamese
      StrCpy $YestPlayMessage "YestPlay cần Microsoft Edge WebView2 Runtime, nhưng nó không chạy trên máy tính này (bị thiếu hoặc bị hỏng). Hãy cài đặt từ trang của Microsoft, rồi chạy lại trình cài đặt YestPlay.$\n$\nMở trang của Microsoft ngay bây giờ?"
    ${CaseElse}
      StrCpy $YestPlayMessage "YestPlay needs Microsoft Edge WebView2 Runtime, and it isn't working on this PC (it's missing or damaged). Install it from Microsoft's page, then run YestPlay's setup again.$\n$\nOpen Microsoft's page now?"
  ${EndSelect}
FunctionEnd

; 安裝任何檔案之前先檢查：YestPlay 的視窗靠 WebView2 顯示，沒有可運行的 WebView2 便根本開不起來。
; 此時提示玩家、提供開啟 Microsoft 頁面的選項，然後中止安裝，不繼續進行。靜默安裝則不詢問、直接中止。
!macro NSIS_HOOK_PREINSTALL
  Call YestPlayFindWebView2
  ${If} $YestPlayWebView2 == ""
    Call YestPlayWebView2Message
    MessageBox MB_ICONSTOP|MB_YESNO "$YestPlayMessage" /SD IDNO IDNO +2
    ExecShell "open" "${YESTPLAY_WEBVIEW2_PAGE}"
    Abort "WebView2 Runtime: missing or damaged"
  ${EndIf}
!macroend
