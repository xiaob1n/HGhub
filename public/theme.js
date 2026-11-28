// 在样式加载前恢复外观，服务器 CSP 无需为此放开内联脚本。
try {
  if (JSON.parse(localStorage.getItem("hpp.theme") || '"dark"') === "light") document.documentElement.classList.add("theme-light");
} catch (error) {
  // 浏览器禁止本地存储或旧值损坏时，首次渲染使用默认深色。
}
